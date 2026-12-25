from __future__ import annotations

import json
import re
from html.parser import HTMLParser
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


class _WebsiteRequirements(HTMLParser):
    def __init__(self):
        super().__init__()
        self.found = False
        self.active = False
        self.heading: list[str] | None = None
        self.label: list[str] | None = None
        self.key = ""
        self.row: list[str] = []
        self.text: list[str] = []
        self.requirements: list[ModRequirement] = []
        self.in_link = False

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]):
        if tag in {"h2", "h3"}:
            if self.active:
                self._finish_row()
                self.active = False
            self.heading = [] if tag == "h2" else None
        elif tag == "a" and self.active:
            self._finish_row()
            href = dict(attrs).get("href") or ""
            parts = urlsplit(href)
            if parts.netloc and parts.hostname not in {"fh2mods.com", "www.fh2mods.com"}:
                self.key = ""
            else:
                match = re.fullmatch(r"/mods/([a-z0-9]+(?:-[a-z0-9]+)*)", parts.path)
                self.key = match.group(1) if match else ""
            self.label = []
            self.in_link = True

    def handle_endtag(self, tag: str):
        if tag == "h2" and self.heading is not None:
            if "".join(self.heading).strip().casefold() == "requirements":
                self.found = True
                self.active = True
            self.heading = None
        elif tag == "a":
            self.in_link = False
        elif tag == "section" and self.active:
            self._finish_row()
            self.active = False

    def handle_data(self, data: str):
        if self.heading is not None:
            self.heading.append(data)
        elif self.active:
            self.text.append(data)
            if self.in_link and self.label is not None:
                self.label.append(data)
            elif self.label is not None:
                self.row.append(data)

    def _finish_row(self):
        if self.label is None:
            return
        label = "".join(self.label).strip()
        text = " ".join(self.row)
        status = re.search(r"\b(Required|Optional)\b", text, re.IGNORECASE)
        if not label or not status:
            raise RegistryError("FH2Mods returned an unrecognized website requirement row.")
        version = ""
        if re.search(r"\bVersion\b", text, re.IGNORECASE):
            match = re.search(r"\bVersion\s+([vV]?\d+(?:\.\d+)*)(?:\s+or newer|\+)?", text, re.IGNORECASE)
            if not match:
                raise RegistryError(f"Could not read the website version requirement for {label}.")
            version = match.group(1)
        self.requirements.append(ModRequirement(self.key, label, version, status.group(1).casefold() == "required"))
        self.label = None
        self.row = []

    def result(self) -> tuple[ModRequirement, ...]:
        self._finish_row()
        if not self.found:
            raise RegistryError("FH2Mods did not return its website Requirements section.")
        if not self.requirements and not re.search(r"\bno requirements\b", " ".join(self.text), re.IGNORECASE):
            raise RegistryError("Could not confirm whether the FH2Mods website lists any requirements.")
        return tuple(self.requirements)


def fetch_website_requirements(slug: str) -> tuple[ModRequirement, ...]:
    if not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", slug):
        raise RegistryError("The website requirement lookup needs a valid catalog slug.")
    url = f"https://fh2mods.com/mods/{slug}?tab=requirements"
    request = urllib.request.Request(url, headers={"Accept": "text/html", "User-Agent": "Anthem-Mod-Loader"})
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            final = urlsplit(response.geturl())
            if final.scheme != "https" or final.hostname not in {"fh2mods.com", "www.fh2mods.com"} or final.path != f"/mods/{slug}":
                raise RegistryError("The website requirements lookup redirected outside the selected FH2Mods page.")
            raw = response.read(5 * 1024 * 1024 + 1)
            if len(raw) > 5 * 1024 * 1024:
                raise RegistryError("The website requirements page exceeded the 5 MiB response limit.")
    except urllib.error.HTTPError as error:
        retry = error.headers.get("Retry-After", "")
        suffix = f" Retry after {retry} seconds." if retry else ""
        raise RegistryError(f"FH2Mods website requirements returned HTTP {error.code}.{suffix}") from error
    except (urllib.error.URLError, TimeoutError) as error:
        raise RegistryError(f"Could not read FH2Mods website requirements: {error}") from error
    parser = _WebsiteRequirements()
    parser.feed(raw.decode("utf-8", errors="replace"))
    return parser.result()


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
