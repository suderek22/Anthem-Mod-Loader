from __future__ import annotations

import tempfile
import io
import unittest
import urllib.error
import zipfile
from pathlib import Path
from unittest.mock import patch

from anthem_mod_loader.github import GitHubError, has_newer_version, latest_release
from anthem_mod_loader.logs import inspect_mod_health
from anthem_mod_loader.platform import (
    InstalledMod,
    install_mod_archive,
    list_installed_mods,
    set_mod_enabled,
    uninstall_mod,
    read_game_info,
    archive_conflicts,
)
from anthem_mod_loader.registry import fetch_catalog, fetch_website_requirements, RegistryError


class PlatformTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.mods = self.root / "fh2-mods"
        self.mods.mkdir()
        (self.root / "azimuth.exe").write_bytes(b"")
        (self.mods / "Sample.dll").write_bytes(b"old")
        (self.mods / "Sample.ini").write_text("[sample]\nvalue=1\n", encoding="utf-8")
        (self.mods / "platform-mods.txt").write_text(
            "# metadata\nSample.dll\tSample Mod\t1.2.0\tA description\tsuderek22/Sample\t0\n",
            encoding="utf-8",
        )

    def test_discovery_and_platform_native_toggle_preserve_comments(self):
        (self.mods / "platform-disabled.txt").write_text(
            "# user comment\nOther.dll\n", encoding="utf-8"
        )
        mods = list_installed_mods(self.root)
        self.assertEqual(mods[0].name, "Sample Mod")
        self.assertEqual(mods[0].version, "1.2.0")
        self.assertTrue(mods[0].enabled)

        set_mod_enabled(self.mods, "Sample.dll", enabled=False)
        self.assertIn("sample.dll", (self.mods / "platform-disabled.txt").read_text(encoding="utf-8").casefold())
        self.assertIn("# user comment", (self.mods / "platform-disabled.txt").read_text(encoding="utf-8"))
        self.assertFalse(list_installed_mods(self.root)[0].enabled)
        set_mod_enabled(self.mods, "Sample.dll", enabled=True)
        self.assertNotIn("sample.dll", (self.mods / "platform-disabled.txt").read_text(encoding="utf-8").casefold())

    def test_uninstall_removes_only_matching_ini_and_clears_native_disable_entry(self):
        (self.mods / "platform-disabled.txt").write_text("sample.dll\nKeep.dll\n", encoding="utf-8")
        (self.mods / "Keep.ini").write_text("keep", encoding="utf-8")
        removed = uninstall_mod(self.mods, "Sample.dll")
        self.assertEqual({path.name for path in removed}, {"Sample.dll", "Sample.ini"})
        self.assertTrue((self.mods / "Keep.ini").exists())
        self.assertEqual((self.mods / "platform-disabled.txt").read_text(encoding="utf-8"), "Keep.dll\n")

    def test_log_health_reports_explicit_failure_and_success(self):
        log = self.mods / "platform.log"
        mod = list_installed_mods(self.root)[0]
        log.write_text("12:00:00.000 [Sample Mod] registered successfully\n", encoding="utf-8")
        self.assertEqual(inspect_mod_health(log, mod).status, "OK")
        log.write_text("12:00:00.000 [Sample Mod] error: initialization failed\n", encoding="utf-8")
        health = inspect_mod_health(log, mod)
        self.assertEqual(health.status, "WARNING")
        self.assertIn("initialization failed", health.excerpts[0])

    def test_log_health_ignores_normal_resource_failures_and_zero_error_diagnostics(self):
        log = self.mods / "platform.log"
        mod = list_installed_mods(self.root)[0]
        log.write_text(
            "12:00:00.000 [Sample Mod] registered successfully\n"
            "12:00:01.000 [Sample Mod] diag resource-failedD: asset missing\n"
            "12:00:02.000 [Sample Mod] hooked instruction for diag resource failure A\n"
            "12:00:03.000 [Sample Mod] diag complete error=0\n",
            encoding="utf-8",
        )
        self.assertEqual(inspect_mod_health(log, mod).status, "OK")

    def test_archive_install_updates_only_selected_dll_and_preserves_ini(self):
        archive = self.root / "sample.zip"
        with zipfile.ZipFile(archive, "w") as output:
            output.writestr("release/Sample.dll", b"new")
            output.writestr("release/Sample.ini", b"[sample]\nvalue=2\n")
            output.writestr("release/README.txt", b"readme")
        result = install_mod_archive(archive, self.mods, "Sample.dll", overwrite_dll=True)
        self.assertEqual(result.installed, ["Sample.dll"])
        self.assertEqual(result.preserved_ini, ["Sample.ini"])
        self.assertEqual((self.mods / "Sample.dll").read_bytes(), b"new")
        self.assertIn("value=1", (self.mods / "Sample.ini").read_text(encoding="utf-8"))

    def test_archive_preflight_reports_all_conflicts_without_changing_files(self):
        bank = self.mods / "HonkHonk" / "sound.bank"
        bank.parent.mkdir()
        bank.write_bytes(b"old bank")
        archive = self.root / "sample.zip"
        with zipfile.ZipFile(archive, "w") as output:
            output.writestr("fh2-mods/Sample.dll", b"new")
            output.writestr("fh2-mods/Sample.ini", b"default")
            output.writestr("fh2-mods/HonkHonk/sound.bank", b"new bank")
        self.assertEqual(set(archive_conflicts(archive, self.mods)), {"Sample.dll", "HonkHonk/sound.bank"})
        self.assertEqual((self.mods / "Sample.dll").read_bytes(), b"old")
        self.assertEqual(bank.read_bytes(), b"old bank")
        with self.assertRaises(FileExistsError):
            install_mod_archive(archive, self.mods)
        install_mod_archive(archive, self.mods, overwrite_dll=True)
        self.assertEqual(bank.read_bytes(), b"new bank")
        self.assertIn("value=1", (self.mods / "Sample.ini").read_text())

    def test_dll_properties_fill_missing_versions_but_do_not_replace_metadata(self):
        (self.root / "winmm.dll").write_bytes(b"loader")
        with patch("anthem_mod_loader.platform.file_version", return_value="0.6.1.0"):
            mods = list_installed_mods(self.root)
        self.assertEqual(next(mod for mod in mods if mod.dll_name == "winmm.dll").version, "0.6.1")
        self.assertEqual(next(mod for mod in mods if mod.dll_name == "Sample.dll").version, "1.2.0")

    def test_archive_path_traversal_and_ambiguous_dlls_are_rejected(self):
        traversal = self.root / "traversal.zip"
        with zipfile.ZipFile(traversal, "w") as output:
            output.writestr("../outside.dll", b"bad")
            output.writestr("Sample.dll", b"new")
        with self.assertRaisesRegex(ValueError, "Unsafe relative path"):
            install_mod_archive(traversal, self.mods, overwrite_dll=True)

        ambiguous = self.root / "ambiguous.zip"
        with zipfile.ZipFile(ambiguous, "w") as output:
            output.writestr("One.dll", b"one")
            output.writestr("Two.dll", b"two")
        with self.assertRaisesRegex(ValueError, "multiple mod DLLs"):
            install_mod_archive(ambiguous, self.mods)

    def test_platform_proxy_dll_is_never_installed_from_archive(self):
        archive = self.root / "proxy.zip"
        with zipfile.ZipFile(archive, "w") as output:
            output.writestr("DWrite.dll", b"proxy")
        with self.assertRaisesRegex(ValueError, "installable mod DLL"):
            install_mod_archive(archive, self.mods)

    def test_update_tracks_nested_resources_removes_stale_assets_and_preserves_ini(self):
        manifests = self.root / "appdata" / "manifests"
        (self.mods / "Sample.ini").unlink()
        first = self.root / "first.zip"
        with zipfile.ZipFile(first, "w") as output:
            output.writestr("release/fh2-mods/Sample.dll", b"new")
            output.writestr("release/fh2-mods/HonkHonk/old.bank", b"old resource")
            output.writestr("release/fh2-mods/Sample.ini", b"value=2")
            output.writestr("release/fh2-mods/platform-mods.txt", b"must not install")
        installed = install_mod_archive(
            first,
            self.mods,
            "Sample.dll",
            overwrite_dll=True,
            manifest_dir=manifests,
        )
        self.assertEqual((self.mods / "HonkHonk" / "old.bank").read_bytes(), b"old resource")
        (self.mods / "Sample.ini").write_text("user_config=customized", encoding="utf-8")
        self.assertIn(
            "Sample.dll\tSample Mod",
            (self.mods / "platform-mods.txt").read_text(encoding="utf-8"),
        )
        self.assertIn("HonkHonk/old.bank", installed.files)

        second = self.root / "second.zip"
        with zipfile.ZipFile(second, "w") as output:
            output.writestr("release/fh2-mods/Sample.dll", b"newer")
            output.writestr("release/fh2-mods/HonkHonk/new.bank", b"new resource")
        updated = install_mod_archive(
            second,
            self.mods,
            "Sample.dll",
            overwrite_dll=True,
            manifest_dir=manifests,
        )
        self.assertEqual((self.mods / "Sample.dll").read_bytes(), b"newer")
        self.assertEqual((self.mods / "HonkHonk" / "new.bank").read_bytes(), b"new resource")
        self.assertFalse((self.mods / "HonkHonk" / "old.bank").exists())
        self.assertEqual(updated.removed_files, ["HonkHonk/old.bank"])
        self.assertEqual(
            (self.mods / "Sample.ini").read_text(encoding="utf-8"),
            "user_config=customized",
        )

        removed = uninstall_mod(self.mods, "Sample.dll", manifests)
        self.assertEqual(
            {path.relative_to(self.mods).as_posix() for path in removed},
            {"Sample.dll", "Sample.ini", "HonkHonk/new.bank"},
        )
        self.assertFalse((self.mods / "HonkHonk").exists())

    def test_root_loader_install_preserves_config_and_ignores_other_proxy_dlls(self):
        archive = self.root / "loader.zip"
        config = self.root / "FH2_ExtraOptions.ini"
        config.write_text("custom=1", encoding="utf-8")
        with zipfile.ZipFile(archive, "w") as output:
            output.writestr("winmm.dll", b"loader")
            output.writestr("DWrite.dll", b"other loader")
            output.writestr("FH2_ExtraOptions.ini", b"default=1")
            output.writestr("mods/Forza Horizon 2/Feature/plugins/Feature.dll", b"plugin")
        result = install_mod_archive(
            archive, self.root, "winmm.dll", root_loader=True,
            manifest_dir=self.root / "manifests",
        )
        self.assertEqual((self.root / "winmm.dll").read_bytes(), b"loader")
        self.assertFalse((self.root / "DWrite.dll").exists())
        self.assertFalse((self.mods / "winmm.dll").exists())
        self.assertEqual(config.read_text(encoding="utf-8"), "custom=1")
        self.assertIn("mods/Forza Horizon 2/Feature/plugins/Feature.dll", result.files)

    def test_game_discovery_separates_fh3_mods_and_root_platform(self):
        (self.root / "DWrite.dll").write_bytes(b"fh2")
        (self.root / "DINPUT8.dll").write_bytes(b"fh3")
        fh3 = self.root / "fh3-mods"
        fh3.mkdir()
        (fh3 / "Third.dll").write_bytes(b"mod")
        mods = list_installed_mods(self.root, "Forza Horizon 3")
        self.assertEqual({mod.dll_name for mod in mods}, {"Third.dll", "DINPUT8.dll"})
        self.assertTrue(next(mod for mod in mods if mod.dll_name == "DINPUT8.dll").root_loader)

    def test_game_info_resolves_art_hash_and_fast_furious_from_manifest(self):
        for title, name, game in [
            ("1A96545B", "Forza Horizon 2", "Forza Horizon 2"),
            ("4CE1DFAB", "Forza Horizon 3", "Forza Horizon 3"),
            ("1234ABCD", "Forza Horizon 2 Presents Fast &amp; Furious", "Forza Horizon 2 F&F"),
        ]:
            art = self.root / "data" / "titles" / title / "art" / f"different-hash-{title}"
            art.mkdir(parents=True)
            (art / "tile.png").write_bytes(b"tile")
            (art / "AppxManifest.xml").write_text(
                f'<Package xmlns="urn:test"><Identity Version="1.2.3.4"/><Properties><DisplayName>{name}</DisplayName></Properties></Package>',
                encoding="utf-8",
            )
            with patch("anthem_mod_loader.platform.file_version", return_value="9.8.7"):
                info = read_game_info(self.root, game)
            self.assertEqual(info.cover_path, art / "tile.png")
            self.assertEqual(info.version, "1.2.3.4")
            self.assertEqual(info.azimuth_version, "9.8.7")
            self.assertEqual(info.title_id, title)


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.cache = Path(self.temp.name)
        cache_patch = patch("anthem_mod_loader.github._cache_dir", return_value=self.cache)
        cache_patch.start()
        self.addCleanup(cache_patch.stop)

    def test_version_comparison_handles_v_prefix_and_zero_padding(self):
        self.assertTrue(has_newer_version("v1.3.0", "1.2"))
        self.assertFalse(has_newer_version("1.2.0", "v1.2"))
        self.assertFalse(has_newer_version("1.1.9", "1.2.0"))

    def test_extra_options_uses_package_version_not_azimuth_release_tag(self):
        release = {
            "tag_name": "Azimuth_v1.0.4",
            "assets": [{
                "name": "Forza_XB1_Extra_Options_0.6.1-Azimuth.zip",
                "browser_download_url": "https://github.com/RokkuDayo/ForzaHorizon2_ExtraOptions/releases/download/Azimuth_v1.0.4/mod.zip",
            }],
        }
        with patch("anthem_mod_loader.github._release_metadata", return_value=release):
            self.assertIsNone(latest_release("RokkuDayo/ForzaHorizon2_ExtraOptions", "0.6.1"))
            update = latest_release("RokkuDayo/ForzaHorizon2_ExtraOptions", "0.6.0")
        self.assertEqual(update.version, "0.6.1")
        self.assertEqual(update.tag, "Azimuth_v1.0.4")

    def public_responses(self, version="1.2"):
        return [
            (f"https://github.com/owner/repo/releases/tag/v{version}", b""),
            (
                f"https://github.com/owner/repo/releases/expanded_assets/v{version}",
                (
                    f'<a href="/owner/repo/archive/refs/tags/v{version}.zip">Source</a>'
                    f'<a href="https://example.org/owner/repo/releases/download/v{version}/bad.zip">Bad</a>'
                    f'<a href="/owner/repo/releases/download/v{version}/mod%20package.zip">Mod</a>'
                ).encode(),
            ),
        ]

    def test_public_release_lookup_caches_links_and_manual_check_refreshes(self):
        with patch("anthem_mod_loader.github._public_request", side_effect=self.public_responses() * 2) as request:
            update = latest_release("owner/repo", "1.0")
            self.assertEqual(update.version, "1.2")
            self.assertEqual(update.asset_name, "mod package.zip")
            self.assertIsNone(latest_release("owner/repo", "1.2"))
            self.assertEqual(request.call_count, 2)
            self.assertIsNotNone(latest_release("owner/repo", "1.0", force_refresh=True))
        self.assertEqual(request.call_count, 4)
        self.assertEqual(request.call_args_list[0].args[0], "https://github.com/owner/repo/releases/latest")
        self.assertEqual(request.call_args_list[0].kwargs, {"method": "HEAD"})

    def test_expired_release_cache_fetches_new_metadata(self):
        with patch("anthem_mod_loader.github.time.time", return_value=100000), patch(
            "anthem_mod_loader.github._public_request", side_effect=self.public_responses()
        ):
            latest_release("owner/repo", "1.0")
        with patch("anthem_mod_loader.github.time.time", return_value=103601), patch(
            "anthem_mod_loader.github._public_request", side_effect=self.public_responses("2.0")
        ) as request:
            update = latest_release("owner/repo", "1.2")
        self.assertEqual(update.version, "2.0")
        self.assertEqual(request.call_count, 2)

    def test_public_rate_limit_blocks_repeated_requests_until_retry(self):
        error = urllib.error.HTTPError(
            "https://github.com/owner/repo/releases/latest", 429, "Too many requests",
            {"Retry-After": "120"}, io.BytesIO(b""),
        )
        with patch("anthem_mod_loader.github.time.time", return_value=100000), patch(
            "anthem_mod_loader.github.urllib.request.urlopen", side_effect=error
        ) as request:
            with self.assertRaisesRegex(GitHubError, "Retry after"):
                latest_release("owner/repo", "1.0")
            with self.assertRaisesRegex(GitHubError, "Retry after"):
                latest_release("other/repo", "1.0", force_refresh=True)
        request.assert_called_once()
        with patch("anthem_mod_loader.github.time.time", return_value=100121), patch(
            "anthem_mod_loader.github._public_request", side_effect=self.public_responses()
        ):
            self.assertIsNotNone(latest_release("owner/repo", "1.0"))

    def test_forbidden_release_is_not_misreported_as_a_rate_limit(self):
        error = urllib.error.HTTPError(
            "https://github.com/owner/repo/releases/latest", 403, "Forbidden",
            {}, io.BytesIO(b""),
        )
        with patch("anthem_mod_loader.github.urllib.request.urlopen", side_effect=error):
            with self.assertRaisesRegex(GitHubError, "denied access"):
                latest_release("owner/repo", "1.0")
        self.assertFalse((self.cache / "rate-limit-public.json").exists())


class RegistryTests(unittest.TestCase):
    def website_response(self, body: str, url="https://fh2mods.com/mods/engine?tab=requirements"):
        response = io.BytesIO(body.encode("utf-8"))
        response.geturl = lambda: url
        return response

    def test_website_requirements_use_visible_rows_not_related_mods_or_scripts(self):
        page = (
            '<nav><a href="/mods/unrelated">Unrelated</a></nav>'
            '<section><h2>Requirements</h2><div>'
            '<div><a href="/mods/fh2-mod-platform">fh2 mod platform</a><span>Required</span>'
            '<p>Version <!-- -->2.9.3 or newer</p></div>'
            '<div><a href="/mods/fh2-anna">FH2 ANNA</a><span>Required</span>'
            '<p>Version <!-- -->1.2.6 or newer</p></div>'
            '<div><a href="/mods/fh2-nitrosystem">FH2 NitroSystem</a><span>Optional</span>'
            '<p>Version 2.0.2</p></div></div>'
            '<h3>Game and runtime compatibility</h3><p>Azimuth 1.0.4</p></section>'
            '<aside><h2>More mods</h2><a href="/mods/other">Other</a></aside>'
            '<script>Requirements <a href="/mods/script">Script</a>Required Version 99.0</script>'
        )
        with patch("anthem_mod_loader.registry.urllib.request.urlopen", return_value=self.website_response(page)):
            requirements = fetch_website_requirements("engine")
        self.assertEqual([item.key for item in requirements], ["fh2-mod-platform", "fh2-anna", "fh2-nitrosystem"])
        self.assertEqual([item.version for item in requirements], ["2.9.3", "1.2.6", "2.0.2"])
        self.assertEqual([item.required for item in requirements], [True, True, False])

    def test_website_requirements_confirm_empty_and_report_missing_or_invalid_sections(self):
        empty = "<section><h2>Requirements</h2><p>No requirements listed for this mod.</p></section>"
        with patch("anthem_mod_loader.registry.urllib.request.urlopen", return_value=self.website_response(empty)):
            self.assertEqual(fetch_website_requirements("engine"), ())
        for body in (
            "<h2>Sign in</h2>",
            "<section><h2>Requirements</h2><p>Unavailable</p></section>",
            '<section><h2>Requirements</h2><a href="/mods/anna">ANNA</a><p>Required Version unknown</p></section>',
        ):
            with self.subTest(body=body), patch(
                "anthem_mod_loader.registry.urllib.request.urlopen", return_value=self.website_response(body)
            ), self.assertRaises(RegistryError):
                fetch_website_requirements("engine")

    def test_website_requirement_lookup_refuses_unsafe_slug_and_redirect(self):
        with patch("anthem_mod_loader.registry.urllib.request.urlopen") as request:
            with self.assertRaises(RegistryError):
                fetch_website_requirements("../engine")
            request.assert_not_called()
        with patch(
            "anthem_mod_loader.registry.urllib.request.urlopen",
            return_value=self.website_response("", "https://example.org/mods/engine"),
        ), self.assertRaisesRegex(RegistryError, "redirected"):
            fetch_website_requirements("engine")

    def test_requirements_merge_labels_minimum_versions_and_dependency_ids(self):
        payload = {"mods": [{
            "title": "Sample",
            "sourceUrl": "https://example.org/source",
            "requirements": [{"key": "extra-options", "label": "Extra Options", "version": "0.6.0+"}],
            "dependencies": [
                {"id": "extra-options", "version": "0.6.0+"},
                {"id": "fh2-mod-platform", "version": "2.8.0", "required": False},
            ],
        }]}
        with patch("anthem_mod_loader.registry._request_page", return_value=payload):
            mod = fetch_catalog()[0]
        self.assertEqual(len(mod.requirements), 2)
        self.assertEqual(mod.requirements[0].label, "Extra Options")
        self.assertEqual(mod.requirements[0].version, "0.6.0+")
        self.assertEqual(mod.requirements[1].key, "fh2-mod-platform")
        self.assertFalse(mod.requirements[1].required)
        self.assertEqual(mod.source_url, "https://example.org/source")

    def test_catalog_reads_author_and_owner_display_name(self):
        payload = {
            "data": [
                {"title": "One", "slug": "one", "author": "Mod Creator"},
                {"title": "Two", "slug": "two", "owner": {"name": "Owner Display", "username": "account"}},
            ],
            "pagination": {"hasNext": False},
        }
        with patch("anthem_mod_loader.registry._request_page", return_value=payload):
            catalog = fetch_catalog()
        self.assertEqual([mod.author for mod in catalog], ["Mod Creator", "Owner Display"])

    def test_fetch_catalog_follows_all_pages_and_deduplicates_slugs(self):
        pages = [
            {
                "mods": [
                    {"title": f"Mod {index}", "slug": f"mod-{index}", "kind": "mod"}
                    for index in range(100)
                ],
                "pagination": {"hasNext": True},
            },
            {
                "mods": [
                    {"title": f"Mod {index}", "slug": f"mod-{index}", "kind": "mod"}
                    for index in range(100, 161)
                ]
                + [{"title": "Duplicate", "slug": "mod-0", "kind": "mod"}],
                "pagination": {"hasNext": False},
            },
        ]
        with patch("anthem_mod_loader.registry._request_page", side_effect=pages) as request:
            catalog = fetch_catalog()
        self.assertEqual(len(catalog), 161)
        self.assertEqual([mod.slug for mod in catalog[-2:]], ["mod-159", "mod-160"])
        self.assertIn("page=1", request.call_args_list[0].args[0])
        self.assertIn("page=2", request.call_args_list[1].args[0])


if __name__ == "__main__":
    unittest.main()
