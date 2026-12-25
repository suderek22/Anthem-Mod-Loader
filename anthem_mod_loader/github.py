from __future__ import annotations

import json
import re
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from urllib.parse import urlparse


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


def _get_json(url: str) -> dict:
    request = urllib.request.Request(
        url,
        headers={"Accept": "application/vnd.github+json", "User-Agent": "Anthem-Mod-Loader/0.1"},
    )
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            return json.loads(response.read(5 * 1024 * 1024 + 1))
    except urllib.error.HTTPError as error:
        if error.code == 404:
            raise GitHubError("No GitHub release was found for this repository.") from error
        if error.code == 403:
            raise GitHubError("GitHub rate-limited this request. Try again later.") from error
        raise GitHubError(f"GitHub returned HTTP {error.code}.") from error
    except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as error:
        raise GitHubError(f"Could not read the GitHub release: {error}") from error


def latest_release(repository: str, installed_version: str | None) -> ReleaseUpdate | None:
    parts = repository.split("/")
    if len(parts) != 2 or any(not re.fullmatch(r"[A-Za-z0-9_.-]+", part) for part in parts):
        raise GitHubError("The repository metadata is not a valid owner/repository pair.")
    release = _get_json(f"https://api.github.com/repos/{parts[0]}/{parts[1]}/releases/latest")
    tag = str(release.get("tag_name", "")).strip()
    if not tag:
        raise GitHubError("The latest release has no version tag.")
    version = tag.lstrip("vV")
    if installed_version is not None and not has_newer_version(version, installed_version):
        return None
    assets = release.get("assets", [])
    for asset in assets:
        name = str(asset.get("name", ""))
        url = str(asset.get("browser_download_url", ""))
        if name.lower().endswith(".zip") and url.startswith("https://github.com/"):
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
