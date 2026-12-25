from __future__ import annotations

import json
import urllib.error
import urllib.request
from dataclasses import dataclass
from urllib.parse import urlparse


DEFAULT_REGISTRY_URL = "https://fh2mods.com/api/registry/v1"


class RegistryError(RuntimeError):
    pass


@dataclass
class CatalogMod:
    name: str
    description: str
    version: str
    download_url: str
    repository: str
    dll_name: str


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


def fetch_catalog(url: str = DEFAULT_REGISTRY_URL) -> list[CatalogMod]:
    request = urllib.request.Request(
        url,
        headers={"Accept": "application/json", "User-Agent": "Anthem-Mod-Loader/0.1"},
    )
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            payload = json.loads(response.read(5 * 1024 * 1024 + 1))
    except urllib.error.HTTPError as error:
        if error.code == 410:
            raise RegistryError(
                "FH2Mods returned HTTP 410: this registry endpoint is no longer available. "
                "Check the FH2Mods API documentation for its replacement."
            ) from error
        raise RegistryError(f"FH2Mods registry returned HTTP {error.code}.") from error
    except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as error:
        raise RegistryError(f"Could not read the FH2Mods registry: {error}") from error

    catalog: list[CatalogMod] = []
    for item in _catalog_items(payload):
        name = _first(item, "name", "title", "display_name")
        download_url = _first(item, "download_url", "downloadUrl", "download", "asset_url")
        if not name:
            continue
        repository = _first(item, "repository", "repo", "github")
        parsed_repository = urlparse(repository)
        if parsed_repository.hostname == "github.com":
            repository = "/".join(parsed_repository.path.strip("/").split("/")[:2])
        catalog.append(
            CatalogMod(
                name=name,
                description=_first(item, "description", "summary"),
                version=_first(item, "version", "latest_version", "tag_name"),
                download_url=download_url,
                repository=repository,
                dll_name=_first(item, "dll", "dll_name", "file"),
            )
        )
    return catalog
