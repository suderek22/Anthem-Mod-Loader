use crate::core::InstalledMod;
use crate::github;
use crate::registry::{CatalogMod, ModRequirement};
use anyhow::{Context, Result, ensure};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default)]
pub struct DependencyPlan {
    pub install: Vec<CatalogMod>,
    pub enable: Vec<String>,
    pub manual: Vec<String>,
    pub required: HashMap<String, Vec<String>>,
}

pub fn resolve(
    primary: &CatalogMod,
    catalog: &[CatalogMod],
    installed: &[InstalledMod],
    azimuth_version: &str,
    requirements: impl FnMut(&str) -> Result<Vec<ModRequirement>>,
) -> Result<DependencyPlan> {
    resolve_internal(
        std::slice::from_ref(primary),
        catalog,
        installed,
        azimuth_version,
        requirements,
        false,
    )
}

pub fn resolve_all(
    primary: &[CatalogMod],
    catalog: &[CatalogMod],
    installed: &[InstalledMod],
    azimuth_version: &str,
    requirements: impl FnMut(&str) -> Result<Vec<ModRequirement>>,
) -> Result<DependencyPlan> {
    resolve_internal(
        primary,
        catalog,
        installed,
        azimuth_version,
        requirements,
        true,
    )
}

fn resolve_internal(
    primary: &[CatalogMod],
    catalog: &[CatalogMod],
    installed: &[InstalledMod],
    azimuth_version: &str,
    mut requirements: impl FnMut(&str) -> Result<Vec<ModRequirement>>,
    include_primary: bool,
) -> Result<DependencyPlan> {
    struct Resolver<'a, F> {
        catalog: &'a [CatalogMod],
        installed: &'a [InstalledMod],
        azimuth_version: &'a str,
        requirements: F,
        visiting: HashSet<String>,
        visited: HashSet<String>,
        plan: DependencyPlan,
    }
    impl<F: FnMut(&str) -> Result<Vec<ModRequirement>>> Resolver<'_, F> {
        fn walk(&mut self, item: &CatalogMod) -> Result<()> {
            ensure!(
                !item.slug.is_empty(),
                "A dependency has no catalog identifier."
            );
            let key = item.slug.to_lowercase();
            if self.visited.contains(&key) {
                return Ok(());
            }
            ensure!(
                self.visiting.insert(key.clone()),
                "Dependency cycle involving {}.",
                item.name
            );
            ensure!(
                self.visiting.len() + self.visited.len() <= 128,
                "Too many dependencies."
            );
            let website = (self.requirements)(&item.slug)
                .with_context(|| format!("Could not verify requirements for {}", item.name))?;
            let requirements = combine_requirements(&item.requirements, website);
            for requirement in requirements.into_iter().filter(|item| item.required) {
                if !requirement.key.is_empty() {
                    self.plan
                        .required
                        .entry(key.clone())
                        .or_default()
                        .push(requirement.key.to_lowercase());
                }
                if requirement.key.eq_ignore_ascii_case("azimuth") {
                    if !satisfies(self.azimuth_version, &requirement.version) {
                        self.plan.manual.push(format!(
                            "{}: check or update Azimuth manually",
                            requirement.label
                        ));
                    }
                    continue;
                }
                let matches: Vec<_> = self
                    .catalog
                    .iter()
                    .filter(|candidate| {
                        !requirement.key.is_empty()
                            && candidate.slug.eq_ignore_ascii_case(&requirement.key)
                    })
                    .collect();
                if matches.len() != 1 {
                    self.plan.manual.push(format!(
                        "{}: not uniquely available in the catalog",
                        requirement.label
                    ));
                    continue;
                }
                let dependency = matches[0].clone();
                let matches: Vec<_> = self
                    .installed
                    .iter()
                    .filter(|installed| {
                        (!dependency.dll_name.is_empty()
                            && installed
                                .dll_name
                                .eq_ignore_ascii_case(&dependency.dll_name))
                            || (!dependency.repository.is_empty()
                                && github::same_repository(
                                    &installed.repository,
                                    &dependency.repository,
                                ))
                    })
                    .cloned()
                    .collect();
                if matches.len() > 1 {
                    self.plan
                        .manual
                        .push(format!("{}: multiple installed matches", requirement.label));
                    continue;
                }
                self.walk(&dependency)?;
                if let Some(installed) = matches.first() {
                    if !installed.enabled
                        && !self
                            .plan
                            .enable
                            .iter()
                            .any(|name| name.eq_ignore_ascii_case(&installed.dll_name))
                    {
                        self.plan.enable.push(installed.dll_name.clone());
                    }
                    if !satisfies(&installed.version, &requirement.version) {
                        if installed.version.is_empty() {
                            self.plan.manual.push(format!(
                                "{}: installed version is unknown",
                                requirement.label
                            ));
                        } else if dependency.download_url.is_empty()
                            && dependency.repository.is_empty()
                        {
                            self.plan
                                .manual
                                .push(format!("{}: no supported download", requirement.label));
                        } else if !satisfies(&dependency.version, &requirement.version) {
                            self.plan.manual.push(format!(
                                "{}: catalog version does not confirm the required minimum",
                                requirement.label
                            ));
                        } else {
                            self.add_install(dependency);
                        }
                    }
                } else if dependency.download_url.is_empty() && dependency.repository.is_empty() {
                    self.plan
                        .manual
                        .push(format!("{}: no supported download", requirement.label));
                } else if !satisfies(&dependency.version, &requirement.version) {
                    self.plan.manual.push(format!(
                        "{}: catalog version does not confirm the required minimum",
                        requirement.label
                    ));
                } else {
                    self.add_install(dependency);
                }
            }
            self.visiting.remove(&key);
            self.visited.insert(key);
            Ok(())
        }

        fn add_install(&mut self, item: CatalogMod) {
            if !self
                .plan
                .install
                .iter()
                .any(|existing| existing.slug.eq_ignore_ascii_case(&item.slug))
            {
                self.plan.install.push(item);
            }
        }
    }
    let mut resolver = Resolver {
        catalog,
        installed,
        azimuth_version,
        requirements: &mut requirements,
        visiting: HashSet::new(),
        visited: HashSet::new(),
        plan: DependencyPlan::default(),
    };
    for item in primary {
        resolver.walk(item)?;
        if include_primary {
            resolver.add_install(item.clone());
        }
    }
    Ok(resolver.plan)
}

fn satisfies(installed: &str, required: &str) -> bool {
    if required.trim().is_empty() {
        return true;
    }
    match (numeric_version(installed), minimum_version(required)) {
        (Some(installed), Some(minimum)) => !github::has_newer_version(minimum, installed),
        _ => false,
    }
}

fn numeric_version(value: &str) -> Option<&str> {
    let value = value.trim().trim_start_matches(['v', 'V']);
    (!value.is_empty()
        && value
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())))
    .then_some(value)
}

fn minimum_version(value: &str) -> Option<&str> {
    let value = value.trim();
    let value = value.strip_prefix(">=").unwrap_or(value).trim();
    let value = if value.to_ascii_lowercase().ends_with(" or newer") {
        &value[..value.len() - " or newer".len()]
    } else {
        value.strip_suffix('+').unwrap_or(value)
    };
    numeric_version(value)
}

pub(crate) fn combine_requirements(
    api: &[ModRequirement],
    website: Vec<ModRequirement>,
) -> Vec<ModRequirement> {
    let mut result = api.to_vec();
    for requirement in website {
        let existing = result.iter_mut().find(|item| {
            if requirement.key.is_empty() || item.key.is_empty() {
                item.label.eq_ignore_ascii_case(&requirement.label)
            } else {
                item.key.eq_ignore_ascii_case(&requirement.key)
            }
        });
        if let Some(existing) = existing {
            existing.required = requirement.required;
            if existing.version.is_empty()
                || (!requirement.version.is_empty()
                    && github::has_newer_version(&requirement.version, &existing.version))
            {
                existing.version = requirement.version;
            }
        } else {
            result.push(requirement);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    #[ignore = "requires the live FH2Mods service"]
    fn live_catalog_resolves_tire_smoke_platform_dependency() {
        let catalog =
            crate::registry::fetch_catalog(crate::registry::DEFAULT_REGISTRY_URL).unwrap();
        let primary = catalog
            .iter()
            .find(|item| item.slug == "tire-smoke-color")
            .unwrap();
        let plan = resolve(
            primary,
            &catalog,
            &[],
            "1.0.4",
            crate::registry::fetch_website_requirements,
        )
        .unwrap();
        assert!(
            plan.install
                .iter()
                .any(|item| item.slug == "fh2-mod-platform")
        );
        assert!(plan.manual.is_empty(), "{:?}", plan.manual);
    }

    #[test]
    #[ignore = "downloads the live FH2 mod platform into an isolated temporary installation"]
    fn live_platform_package_installs_into_a_temporary_root() {
        let catalog =
            crate::registry::fetch_catalog(crate::registry::DEFAULT_REGISTRY_URL).unwrap();
        let platform = catalog
            .iter()
            .find(|item| item.slug == "fh2-mod-platform")
            .unwrap();
        let mut archive = tempfile::tempfile().unwrap();
        crate::github::download_catalog_asset(&platform.download_url, &mut archive).unwrap();
        let root = tempfile::tempdir().unwrap();
        crate::core::install_mod_archive_file(
            &mut archive,
            root.path(),
            root.path(),
            Some("DWrite.dll"),
            false,
            None,
            true,
            "fh2-mods",
        )
        .unwrap();
        assert!(root.path().join("DWrite.dll").is_file());
    }

    #[test]
    #[ignore = "downloads live FH2 ANNA packages into an isolated temporary installation"]
    fn live_engine_control_installs_missing_anna_first() {
        let catalog =
            crate::registry::fetch_catalog(crate::registry::DEFAULT_REGISTRY_URL).unwrap();
        let primary = catalog
            .iter()
            .find(|item| item.slug == "fh2-anna-enginecontrol")
            .unwrap();
        let installed = [
            InstalledMod {
                dll_name: "DWrite.dll".into(),
                repository: "Trinculo54/FH2-Mod-Platform".into(),
                version: "2.9.3".into(),
                enabled: true,
                root_loader: true,
                ..Default::default()
            },
            InstalledMod {
                dll_name: "winmm.dll".into(),
                repository: "RokkuDayo/ForzaHorizon2_ExtraOptions".into(),
                enabled: true,
                root_loader: true,
                ..Default::default()
            },
        ];
        let plan = resolve(
            primary,
            &catalog,
            &installed,
            "1.0.4",
            crate::registry::fetch_website_requirements,
        )
        .unwrap();
        assert!(plan.manual.is_empty(), "{:?}", plan.manual);
        assert_eq!(
            plan.install
                .iter()
                .map(|item| item.slug.as_str())
                .collect::<Vec<_>>(),
            ["fh2-anna"]
        );
        let anna = catalog.iter().find(|item| item.slug == "fh2-anna").unwrap();
        let bulk = resolve_all(
            &[primary.clone(), anna.clone()],
            &catalog,
            &installed,
            "1.0.4",
            crate::registry::fetch_website_requirements,
        )
        .unwrap();
        assert!(bulk.manual.is_empty(), "{:?}", bulk.manual);
        assert_eq!(
            bulk.install
                .iter()
                .map(|item| item.slug.as_str())
                .collect::<Vec<_>>(),
            ["fh2-anna", "fh2-anna-enginecontrol"]
        );
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("fh2-mods");
        for item in &bulk.install {
            let mut archive = tempfile::tempfile().unwrap();
            crate::github::download_catalog_asset(&item.download_url, &mut archive).unwrap();
            let result = crate::core::install_mod_archive_file(
                &mut archive,
                root.path(),
                &target,
                None,
                false,
                None,
                false,
                "fh2-mods",
            )
            .unwrap_or_else(|error| panic!("Installing {} failed: {error:#}", item.name));
            assert!(!result.installed.is_empty());
        }
        let installed =
            crate::core::list_installed_mods(root.path(), crate::core::Game::Fh2).unwrap();
        assert_eq!(installed.len(), 2);
    }

    fn catalog(slug: &str) -> CatalogMod {
        CatalogMod {
            slug: slug.into(),
            name: slug.into(),
            dll_name: format!("{slug}.dll"),
            repository: format!("owner/{slug}"),
            ..Default::default()
        }
    }

    fn requirement(key: &str, required: bool) -> ModRequirement {
        ModRequirement {
            key: key.into(),
            label: key.into(),
            required,
            ..Default::default()
        }
    }

    #[test]
    fn resolves_required_dependencies_in_order_without_optional_mods() {
        let primary = catalog("primary");
        let first = catalog("first");
        let second = catalog("second");
        let catalog = vec![primary.clone(), first, second];
        let requirements = HashMap::from([
            (
                "primary",
                vec![requirement("first", true), requirement("optional", false)],
            ),
            ("first", vec![requirement("second", true)]),
        ]);
        let result = resolve(&primary, &catalog, &[], "", |slug| {
            Ok(requirements.get(slug).cloned().unwrap_or_default())
        })
        .unwrap();
        assert_eq!(
            result
                .install
                .iter()
                .map(|item| item.slug.as_str())
                .collect::<Vec<_>>(),
            vec!["second", "first"]
        );
        assert!(result.manual.is_empty());
    }

    #[test]
    fn resolves_multiple_profile_mods_with_shared_dependencies_only_once() {
        let first = catalog("first");
        let second = catalog("second");
        let base = catalog("base");
        let catalog = vec![first.clone(), second.clone(), base];
        let result = resolve_all(&[first, second], &catalog, &[], "", |slug| {
            Ok(match slug {
                "first" => vec![requirement("base", true), requirement("optional", false)],
                "second" => vec![requirement("base", true), requirement("first", true)],
                _ => Vec::new(),
            })
        })
        .unwrap();
        assert_eq!(
            result
                .install
                .iter()
                .map(|item| item.slug.as_str())
                .collect::<Vec<_>>(),
            ["base", "first", "second"]
        );
        assert!(result.manual.is_empty());
        assert_eq!(result.required["first"], ["base"]);
        assert_eq!(result.required["second"], ["base", "first"]);
    }

    #[test]
    fn detects_cycles_and_reports_unknown_required_dependencies() {
        let primary = catalog("primary");
        let catalog = vec![primary.clone()];
        assert!(
            resolve(&primary, &catalog, &[], "", |_| Ok(vec![requirement(
                "primary", true
            )]))
            .is_err()
        );
        let result = resolve(&primary, &catalog, &[], "", |_| {
            Ok(vec![requirement("missing", true)])
        })
        .unwrap();
        assert_eq!(result.manual.len(), 1);
        assert!(result.install.is_empty());
    }

    #[test]
    fn combines_api_requirements_with_verified_website_optionality() {
        let mut primary = catalog("primary");
        primary.requirements = vec![requirement("from-api", true), requirement("shared", true)];
        let available = vec![primary.clone(), catalog("from-api"), catalog("shared")];
        let result = resolve(&primary, &available, &[], "", |slug| {
            Ok(if slug == "primary" {
                vec![requirement("shared", false)]
            } else {
                Vec::new()
            })
        })
        .unwrap();
        assert_eq!(result.install.len(), 1);
        assert_eq!(result.install[0].slug, "from-api");
    }

    #[test]
    fn disabled_installed_dependency_is_enabled_not_reinstalled() {
        let primary = catalog("primary");
        let dependency = catalog("base");
        let installed = InstalledMod {
            dll_name: "base.dll".into(),
            enabled: false,
            version: "1.2.0".into(),
            ..Default::default()
        };
        let mut req = requirement("base", true);
        req.version = "1.0".into();
        let result = resolve(
            &primary,
            &[primary.clone(), dependency],
            &[installed],
            "",
            |slug| {
                Ok(if slug == "primary" {
                    vec![req.clone()]
                } else {
                    Vec::new()
                })
            },
        )
        .unwrap();
        assert_eq!(result.enable, vec!["base.dll"]);
        assert!(result.install.is_empty());
        assert!(result.manual.is_empty());
    }

    #[test]
    fn resolves_required_minimum_with_or_newer_suffix() {
        let mut primary = catalog("engine-control");
        let mut req = requirement("anna", true);
        req.version = "1.2.6 or newer".into();
        primary.requirements = vec![req.clone()];
        let mut dependency = catalog("anna");
        dependency.version = "1.3.2".into();
        let result = resolve(&primary, &[primary.clone(), dependency], &[], "", |slug| {
            Ok(if slug == "engine-control" {
                req.version = "1.2.6".into();
                vec![req.clone()]
            } else {
                Vec::new()
            })
        })
        .unwrap();
        assert_eq!(result.install.len(), 1);
        assert_eq!(result.install[0].slug, "anna");
        assert!(result.manual.is_empty());
        assert!(!satisfies("1.2.5", "1.2.6 or newer"));
        assert!(satisfies("1.2.6", ">= v1.2.6"));
        assert!(satisfies("1.3.0", "1.2.6+"));
        assert!(!satisfies("2.1.0", "2.0.2, 2.0.3 or 2.1.0"));
        assert!(!satisfies("1..2", "1.0"));
    }
}
