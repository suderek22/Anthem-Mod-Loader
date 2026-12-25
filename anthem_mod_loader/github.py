from __future__ import annotations

import json
import hashlib
import os
import re
import threading
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from datetime import datetime
from email.utils import parsedate_to_datetime
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import quote, unquote, urljoin, urlparse

from .platform import _atomic_write, EXTRA_OPTIONS_REPOSITORY


RELEASE_CACHE_SECONDS = 60 * 60
_RELEASE_LOCK = threading.RLock()


class GitHubError(RuntimeError):
    pass


@dataclass
class ReleaseUpdate:
    repository: str
    tag: str
    version: str
    download_url: str
    asset_name: str


def version_key(value: str) -> tuple[int, ...]:
    parts = re.findall(r"\d+", value.strip().lstrip("vV"))
    return tuple(int(part) for part in parts) if parts else (0,)


def has_newer_version(latest: str, installed: str) -> bool:
    new = version_key(latest)
    old = version_key(installed)
    width = max(len(new), len(old))
    return new + (0,) * (width - len(new)) > old + (0,) * (width - len(old))


def _cache_dir() -> Path:
    return Path(os.environ.get("LOCALAPPDATA", str(Path.home()))) / "AnthemModLoader" / "github-cache"


def _read_cache(path: Path) -> dict | None:
    if not path.is_file():
        return None
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise GitHubError(f"Could not read GitHub cache {path}. Clear cached checks in Settings. {error}") from error
    if not isinstance(value, dict):
        raise GitHubError("Invalid GitHub cache. Clear cached checks in Settings.")
    return value


def _write_cache(path: Path, payload: dict) -> None:
    try:
        _atomic_write(path, json.dumps(payload).encode("utf-8"))
    except OSError as error:
        raise GitHubError(f"Could not save GitHub check cache: {error}") from error


def clear_release_cache() -> None:
    with _RELEASE_LOCK:
        for path in _cache_dir().glob("release-*.json"):
            path.unlink()


def _rate_limit_message(reset: float) -> str:
    when = datetime.fromtimestamp(reset).astimezone().strftime("%H:%M:%S %Z")
    return f"GitHub temporarily limited public release requests. Retry after {when}. Cached checks remain available."


def _http_error(status: int, headers: dict) -> None:
    limited = status == 429 or (status in (403, 503) and bool(headers.get("retry-after")))
    if limited:
        now = time.time()
        reset = now + 60
        value = headers.get("x-ratelimit-reset", "")
        if value.isdigit():
            reset = max(reset, float(value))
        retry = headers.get("retry-after", "")
        if retry.isdigit():
            reset = max(reset, now + int(retry))
        elif retry:
            try:
                reset = max(reset, parsedate_to_datetime(retry).timestamp())
            except (TypeError, ValueError, OverflowError):
                pass
        _write_cache(_cache_dir() / "rate-limit-public.json", {"reset": reset})
        raise GitHubError(_rate_limit_message(reset))
    if status == 404:
        raise GitHubError("No GitHub release was found for this repository.")
    if status in (401, 403):
        raise GitHubError(f"GitHub denied access to this public release (HTTP {status}).")
    raise GitHubError(f"GitHub public releases returned HTTP {status}.")


def _public_request(url: str, method: str = "GET") -> tuple[str, bytes]:
    request = urllib.request.Request(
        url, method=method, headers={"User-Agent": "Anthem-Mod-Loader/0.2", "Accept": "text/html"},
    )
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            final = response.geturl()
            parsed = urlparse(final)
            if parsed.scheme != "https" or parsed.hostname != "github.com":
                raise GitHubError("The release lookup redirected outside GitHub HTTPS.")
            body = response.read(5 * 1024 * 1024 + 1) if method != "HEAD" else b""
    except urllib.error.HTTPError as error:
        with error:
            _http_error(error.code, {key.casefold(): value for key, value in error.headers.items()})
    except (urllib.error.URLError, TimeoutError) as error:
        raise GitHubError(f"Could not read the public GitHub release: {error}") from error
    if len(body) > 5 * 1024 * 1024:
        raise GitHubError("GitHub release response exceeds the 5 MiB limit.")
    return final, body


class _AssetLinks(HTMLParser):
    def __init__(self, repository: str, tag: str):
        super().__init__()
        self.prefix = f"/{repository}/releases/download/{tag}/".casefold()
        self.assets: list[dict[str, str]] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        if tag != "a":
            return
        href = dict(attrs).get("href")
        if not href:
            return
        url = urljoin("https://github.com", href)
        parsed = urlparse(url)
        path = unquote(parsed.path)
        if parsed.scheme == "https" and parsed.hostname == "github.com" and path.casefold().startswith(self.prefix):
            name = path.rsplit("/", 1)[-1]
            if name.casefold().endswith(".zip"):
                self.assets.append({"name": name, "browser_download_url": url})


def _release_metadata(repository: str, force_refresh: bool = False) -> dict:
    with _RELEASE_LOCK:
        cache = _cache_dir() / f"release-{hashlib.sha256(repository.casefold().encode('utf-8')).hexdigest()}.json"
        stored = _read_cache(cache)
        if stored and not force_refresh:
            fetched = stored.get("fetched_at")
            payload = stored.get("release")
            if not isinstance(fetched, (int, float)) or not isinstance(payload, dict):
                raise GitHubError("Invalid GitHub release cache. Clear cached checks in Settings.")
            if not isinstance(payload.get("tag_name"), str) or not isinstance(payload.get("assets"), list) or any(
                not isinstance(asset, dict) or not isinstance(asset.get("name"), str)
                or not isinstance(asset.get("browser_download_url"), str)
                for asset in payload["assets"]
            ):
                raise GitHubError("Invalid GitHub release cache. Clear cached checks in Settings.")
            if 0 <= time.time() - fetched < RELEASE_CACHE_SECONDS:
                return payload
        cooldown = _read_cache(_cache_dir() / "rate-limit-public.json")
        if cooldown:
            reset = cooldown.get("reset")
            if not isinstance(reset, (int, float)):
                raise GitHubError("Invalid GitHub rate-limit cache.")
            if reset > time.time():
                raise GitHubError(_rate_limit_message(reset))
        final, _ = _public_request(f"https://github.com/{repository}/releases/latest", method="HEAD")
        path = unquote(urlparse(final).path)
        project, marker, tag = path.partition("/releases/tag/")
        project = project.strip("/")
        if not marker or not tag or not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", project):
            raise GitHubError("GitHub did not redirect to a recognized latest release.")
        _, body = _public_request(f"https://github.com/{project}/releases/expanded_assets/{quote(tag, safe='')}")
        parser = _AssetLinks(project, tag)
        parser.feed(body.decode("utf-8", errors="replace"))
        payload = {"tag_name": tag, "assets": parser.assets}
        _write_cache(cache, {"fetched_at": time.time(), "release": payload})
        return payload


def latest_release(repository: str, installed_version: str | None, force_refresh: bool = False) -> ReleaseUpdate | None:
    parts = repository.split("/")
    if len(parts) != 2 or any(not re.fullmatch(r"[A-Za-z0-9_.-]+", part) for part in parts):
        raise GitHubError("The repository metadata is not a valid owner/repository pair.")
    release = _release_metadata(repository, force_refresh=force_refresh)
    tag = str(release.get("tag_name", "")).strip()
    if not tag:
        raise GitHubError("The latest release has no version tag.")
    version = tag.lstrip("vV")
    extra_options = repository.casefold() == EXTRA_OPTIONS_REPOSITORY.casefold()
    if not extra_options and installed_version is not None and not has_newer_version(version, installed_version):
        return None
    assets = release.get("assets", [])
    for asset in assets:
        name = str(asset.get("name", ""))
        url = str(asset.get("browser_download_url", ""))
        if name.lower().endswith(".zip") and url.startswith("https://github.com/"):
            version = tag.lstrip("vV")
            if extra_options:
                match = re.search(r"Extra[_ -]Options[_ -](\d+(?:\.\d+)+)", name, re.IGNORECASE)
                if not match:
                    continue
                version = match.group(1)
            if installed_version is not None and not has_newer_version(version, installed_version):
                return None
            return ReleaseUpdate(repository, tag, version, url, name)
    raise GitHubError(f"Release {tag} has no downloadable ZIP asset.")


def download_release(update: ReleaseUpdate, destination: Path) -> Path:
    request = urllib.request.Request(update.download_url, headers={"User-Agent": "Anthem-Mod-Loader/0.1"})
    try:
        with urllib.request.urlopen(request, timeout=45) as response:
            final = urlparse(response.geturl())
            if final.scheme != "https" or final.hostname not in {
                "github.com",
                "objects.githubusercontent.com",
                "release-assets.githubusercontent.com",
            }:
                raise GitHubError("The release download redirected outside GitHub's HTTPS hosts.")
            size = response.headers.get("Content-Length")
            if size and int(size) > 200 * 1024 * 1024:
                raise GitHubError("The release archive is larger than the 200 MiB safety limit.")
            data = response.read(200 * 1024 * 1024 + 1)
            if len(data) > 200 * 1024 * 1024:
                raise GitHubError("The release archive is larger than the 200 MiB safety limit.")
    except (urllib.error.URLError, TimeoutError, ValueError) as error:
        if isinstance(error, GitHubError):
            raise
        raise GitHubError(f"Could not download the release asset: {error}") from error
    destination.write_bytes(data)
    return destination
