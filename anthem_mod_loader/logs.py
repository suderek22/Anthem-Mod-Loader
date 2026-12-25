from __future__ import annotations

import re
from dataclasses import dataclass
from pathlib import Path

from .platform import InstalledMod


@dataclass
class ModHealth:
    status: str
    summary: str
    excerpts: list[str]


_TAG = re.compile(r"^\s*\d{2}:\d{2}:\d{2}\.\d+\s+\[([^\]]+)]\s*(.*)$")
_BAD = re.compile(
    r"(?:\berror\s*:|\bfailure\b|\bcrashed\b|\bfailed to (?:load|register|start|initiali[sz]e)\b|"
    r"\b(?:could not|couldn't|unable to|didn't) (?:load|register|start|initiali[sz]e)\b)",
    re.I,
)
_GOOD = re.compile(r"\b(registered|initiali[sz]ed|starts first|loaded\b|successfully)\b", re.I)


def latest_platform_log(mods_dir: Path) -> Path | None:
    candidates = [mods_dir / "platform.log"]
    archive_dir = mods_dir / "platform-logs"
    if archive_dir.is_dir():
        candidates.extend(archive_dir.glob("platform-*.log"))
    existing = [path for path in candidates if path.is_file()]
    return max(existing, key=lambda item: item.stat().st_mtime_ns) if existing else None


def inspect_mod_health(log_path: Path | None, mod: InstalledMod) -> ModHealth:
    if not mod.enabled:
        return ModHealth("OFF", "Disabled in platform settings; takes effect on next game start.", [])
    if not log_path or not log_path.is_file():
        return ModHealth("UNKNOWN", "No platform log is available.", [])
    lines = log_path.read_text(encoding="utf-8-sig", errors="replace").splitlines()
    names = {mod.name.casefold(), Path(mod.dll_name).stem.casefold()}
    relevant: list[tuple[str, str]] = []
    for line in lines:
        match = _TAG.match(line)
        if match and match.group(1).casefold() in names:
            relevant.append((match.group(2), line))
            continue
        if mod.dll_name.casefold() in line.casefold():
            relevant.append((line, line))
    errors = [
        line
        for body, line in relevant
        if _BAD.search(body)
        and "resource-failedd" not in body.casefold()
        and not re.search(r"\bdiag\b.*\bresource[- ]fail(?:ed|ure)\b", body, re.I)
        and not re.search(r"\berror\s*=\s*0\b", body, re.I)
        and not re.search(r"\bcould(?:n't| not) check github\b", body, re.I)
    ]
    if errors:
        return ModHealth("WARNING", f"{len(errors)} error/failure log line(s) found for this mod.", errors[-5:])
    confirmations = [line for body, line in relevant if _GOOD.search(body)]
    if confirmations:
        return ModHealth("OK", "Initialization activity is present with no explicit error reported.", confirmations[-3:])
    if relevant:
        return ModHealth("CHECK", "The mod has log entries, but no clear initialization result was found.", [line for _, line in relevant[-3:]])
    return ModHealth("UNKNOWN", "No initialization entry for this mod was found in the latest log.", [])


def read_log_excerpt(log_path: Path | None, max_lines: int = 1500) -> str:
    if not log_path or not log_path.is_file():
        return "No platform.log or session log is available."
    lines = log_path.read_text(encoding="utf-8-sig", errors="replace").splitlines()
    return "\n".join(lines[-max_lines:])
