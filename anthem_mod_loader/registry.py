from __future__ import annotations

import json
import urllib.error
import urllib.request
from dataclasses import dataclass
from urllib.parse import parse_qsl, urlencode, urlsplit, urlunsplit


DEFAULT_REGISTRY_URL = "https://fh2mods.com/api/mods/v1?kind=all"
PAGE_LIMIT = 100
MAX_PAGES = 100


class RegistryError(RuntimeError):
    pass


@dataclass
class ModRequirement:
    key: str
    label: str
    version: str = ""
    required: bool = True

    def __str__(self) -> str:
        return f"{self.label} {self.version}".strip()


@dataclass
class CatalogMod:
    name: str
    description: str
    version: str
    download_url: str
    repository: str
    dll_name: str
    slug: str = ""
    kind: str = "mod"
    category: str = ""
    canonical_url: str = ""
    requirements: tuple[ModRequirement, ...] = ()
    published_at: str = ""
    cover_url: str = ""
    author: str = ""
    source_url: str = ""


def _first(item: dict, *keys: str) -> str:
    for key in keys:
        value = item.get(key)
        if isinstance(value, str) and value.strip():
            return value.strip()
    return ""


def _catalog_items(payload: object) -> list[dict]:
    if isinstance(payload, list):
        return [item for item in payload if isinstance(item, dict)]
    if isinstance(payload, dict):
        for key in ("mods", "items", "results", "data"):
            value = payload.get(key)
            if isinstance(value, list):
                return [item for item in value if isinstance(item, dict)]
            if isinstance(value, dict):
                nested = _catalog_items(value)
                if nested:
                    return nested
    raise RegistryError("The registry response did not contain a recognized mod list.")


def _page_url(url: str, page: int) -> str:
    parts = urlsplit(url)
    query = dict(parse_qsl(parts.query, keep_blank_values=True))
    query.update(kind="all", limit=str(PAGE_LIMIT), page=str(page))
    return urlunsplit((parts.scheme, parts.netloc, parts.path, urlencode(query), ""))


def _request_page(url: str) -> dict:
    request = urllib.request.Request(url, headers={"Accept": "application/json", "User-Agent": "Anthem-Mod-Loader/0.1"})
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            raw = response.read(16 * 1024 * 1024 + 1)
            if len(raw) > 16 * 1024 * 1024:
                raise RegistryError("FH2Mods catalog page exceeded the 16 MiB response limit.")
            payload = json.loads(raw)
    except urllib.error.HTTPError as error:
        try:
            body = json.loads(error.read(64 * 1024))
            message = body.get("error", {}).get("message", "")
        except (json.JSONDecodeError, AttributeError):
            message = ""
        if error.code == 429:
            retry_after = error.headers.get("Retry-After", "")
            suffix = f" Retry after {retry_after} seconds." if retry_after else " Retry later."
            raise RegistryError(f"FH2Mods rate-limited the catalog request.{suffix} {message}".strip()) from error
        raise RegistryError(message or f"FH2Mods registry returned HTTP {error.code}.") from error
    except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as error:
        raise RegistryError(f"Could not read the FH2Mods registry: {error}") from error
    if not isinstance(payload, dict):
        raise RegistryError("FH2Mods returned an invalid catalog response.")
    return payload


def _requirements(item: dict) -> tuple[ModRequirement, ...]:
    result: dict[str, ModRequirement] = {}
    for field in ("requirements", "dependencies"):
        values = item.get(field, [])
        if not isinstance(values, list):
            continue
        for dependency in values:
            if not isinstance(dependency, dict):
                continue
            key = _first(dependency, "key", "id", "slug")
            label = _first(dependency, "label", "name") or key
            if not label:
                continue
            identity = (key or label).casefold()
            existing = result.get(identity)
            version = _first(dependency, "version", "minimumVersion", "minVersion")
            if existing:
                if not existing.version:
                    existing.version = version
                continue
            result[identity] = ModRequirement(key, label, version, dependency.get("required") is not False)
    return tuple(result.values())


def fetch_catalog(url: str = DEFAULT_REGISTRY_URL) -> list[CatalogMod]:
    parsed = urlsplit(url)
    if parsed.scheme != "https" or parsed.hostname not in {"fh2mods.com", "www.fh2mods.com"}:
        raise RegistryError("The catalog URL must use HTTPS on fh2mods.com.")

    catalog: list[CatalogMod] = []
    seen_slugs: set[str] = set()
    for page in range(1, MAX_PAGES + 1):
        payload = _request_page(_page_url(url, page))
        items = _catalog_items(payload)
        for item in items:
            name = _first(item, "title", "name", "display_name")
            if not name:
                continue
            slug = _first(item, "slug", "id")
            if slug and slug.casefold() in seen_slugs:
                continue
            if slug:
                seen_slugs.add(slug.casefold())
            source_url = _first(item, "sourceUrl", "source_url", "repository", "repo", "github")
            source = urlsplit(source_url)
            repository = (
                "/".join(source.path.strip("/").split("/")[:2])
                if source.scheme == "https" and source.hostname == "github.com"
                else ""
            )
            catalog.append(
                CatalogMod(
                    name=name,
                    description=_first(item, "summary", "description"),
                    version=_first(item, "version", "latest_version", "tag_name"),
                    download_url=_first(item, "downloadUrl", "download_url", "download", "asset_url"),
                    repository=repository,
                    dll_name=_first(item, "dll", "dll_name", "dllName", "primaryDll"),
                    slug=slug,
                    kind=_first(item, "kind") or "mod",
                    category=_first(item, "category"),
                    canonical_url=_first(item, "canonicalUrl", "canonical_url"),
                    requirements=_requirements(item),
                    published_at=_first(item, "publishedAt", "createdAt"),
                    cover_url=next(
                        (
                            screenshot["src"]
                            for screenshot in item.get("screenshots", [])
                            if isinstance(screenshot, dict) and isinstance(screenshot.get("src"), str)
                        ),
                        "",
                    ) if isinstance(item.get("screenshots", []), list) else "",
                    author=_first(item, "author", "authorName") or (
                        _first(item["owner"], "name", "username") if isinstance(item.get("owner"), dict) else ""
                    ),
                    source_url=source_url,
                )
            )
        pagination = payload.get("pagination")
        if isinstance(pagination, dict):
            if not pagination.get("hasNext", False):
                break
        elif len(items) < PAGE_LIMIT:
            break
    else:
        raise RegistryError(f"FH2Mods catalog exceeded the {MAX_PAGES}-page safety limit.")
    return catalog
