$ErrorActionPreference = "Stop"

$root = $PSScriptRoot
$manifest = Get-Content -LiteralPath (Join-Path $root "Cargo.toml") -Raw
$package = [regex]::Match($manifest, '(?ms)^\[package\]\s*(.*?)(?=^\[|\z)')
if (-not $package.Success) {
    throw "Cargo.toml does not contain a package section."
}
$versionMatch = [regex]::Match($package.Groups[1].Value, '(?m)^version\s*=\s*"([^"]+)"\s*$')
$authorsMatch = [regex]::Match($package.Groups[1].Value, '(?m)^authors\s*=\s*\[([^\]]+)\]')
if (-not $versionMatch.Success -or -not $authorsMatch.Success) {
    throw "Cargo.toml must declare a package version and author."
}
$version = $versionMatch.Groups[1].Value
$authorMatch = [regex]::Match($authorsMatch.Groups[1].Value, '"([^"]+)"')
if (-not $authorMatch.Success) {
    throw "Cargo.toml package author is empty."
}
$author = $authorMatch.Groups[1].Value
$target = "x86_64-pc-windows-msvc"
$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"

if (-not (Test-Path -LiteralPath $vswhere)) {
    throw "Visual Studio Installer's vswhere.exe was not found. Install Visual Studio Build Tools with the C++ workload."
}

$vsInstall = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if ($LASTEXITCODE -ne 0 -or -not $vsInstall) {
    throw "No Visual Studio C++ x64 build tools installation was found."
}

$vsDevCmd = Join-Path $vsInstall "Common7\Tools\VsDevCmd.bat"
if (-not (Test-Path -LiteralPath $vsDevCmd)) {
    throw "VsDevCmd.bat was not found in the Visual Studio installation."
}

$command = 'call "' + $vsDevCmd + '" -arch=x64 >nul && cd /d "' + $root + '" && cargo test --target ' + $target + ' && cargo build --release --target ' + $target
$originalPath = $env:PATH
try {
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
    & $env:ComSpec /c $command
} finally {
    $env:PATH = $originalPath
}
if ($LASTEXITCODE -ne 0) {
    throw "Rust tests or the release build failed with exit code $LASTEXITCODE."
}

$targetRoot = if ($env:CARGO_TARGET_DIR) {
    if ([System.IO.Path]::IsPathRooted($env:CARGO_TARGET_DIR)) {
        $env:CARGO_TARGET_DIR
    } else {
        Join-Path $root $env:CARGO_TARGET_DIR
    }
} else {
    Join-Path $root "target"
}
$exe = Join-Path $targetRoot "$target\release\anthem-mod-loader.exe"
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
    throw "The release executable was not produced."
}

& $exe --smoke-test
if ($LASTEXITCODE -ne 0) {
    throw "The release executable failed its smoke test with exit code $LASTEXITCODE."
}

$metadata = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($exe)
if ($metadata.FileVersion -notmatch "^$([regex]::Escape($version))(\.0)?$" -or $metadata.ProductVersion -notmatch "^$([regex]::Escape($version))(\.0)?$") {
    throw "Executable version metadata is incorrect: file '$($metadata.FileVersion)', product '$($metadata.ProductVersion)'."
}
if ($metadata.CompanyName -ne $author -or $metadata.ProductName -ne "Anthem Mod Manager") {
    throw "Executable author/product metadata is incorrect."
}

$exeBytes = [System.IO.File]::ReadAllBytes($exe)
$resourceText = [System.Text.Encoding]::Unicode.GetString($exeBytes)
if (-not $resourceText.Contains("Author") -or -not $resourceText.Contains($author)) {
    throw "Executable does not contain its explicit Author property."
}

$dist = Join-Path $root "dist\$version"
$bundle = Join-Path $dist "Anthem Mod Manager"
$expected = @("Anthem Mod Manager.exe", "README.md", "LICENSE")
if (Test-Path -LiteralPath $bundle) {
    $existing = @(Get-ChildItem -LiteralPath $bundle -Force)
    $unexpected = @($existing | Where-Object { $_.PSIsContainer -or $_.Name -notin $expected })
    if ($unexpected.Count -gt 0) {
        throw "Release folder contains unexpected entries: $($unexpected -join ', ')"
    }
} else {
    New-Item -ItemType Directory -Path $bundle -Force | Out-Null
}

Copy-Item -LiteralPath $exe -Destination (Join-Path $bundle "Anthem Mod Manager.exe") -Force
Copy-Item -LiteralPath (Join-Path $root "README.md") -Destination (Join-Path $bundle "README.md") -Force
Copy-Item -LiteralPath (Join-Path $root "LICENSE") -Destination (Join-Path $bundle "LICENSE") -Force
$finalFiles = @(Get-ChildItem -LiteralPath $bundle -Force)
if ($finalFiles.Count -ne $expected.Count -or @($finalFiles | Where-Object { $_.PSIsContainer -or $_.Name -notin $expected }).Count -gt 0) {
    throw "Release folder does not contain exactly the EXE, README, and LICENSE."
}

$zipPath = Join-Path $root "dist\AnthemModManager-$version-win64.zip"
$hashPath = "$zipPath.sha256"
foreach ($output in @($zipPath, $hashPath)) {
    if (Test-Path -LiteralPath $output) {
        Remove-Item -LiteralPath $output -Force
    }
}

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [System.IO.Compression.ZipFile]::Open($zipPath, [System.IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($name in $expected) {
        $source = Join-Path $bundle $name
        [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
            $archive,
            $source,
            "Anthem Mod Manager/$name",
            [System.IO.Compression.CompressionLevel]::Optimal
        ) | Out-Null
    }
} finally {
    $archive.Dispose()
}

$archive = [System.IO.Compression.ZipFile]::OpenRead($zipPath)
try {
    $entries = @($archive.Entries | ForEach-Object { $_.FullName })
    $wanted = @($expected | ForEach-Object { "Anthem Mod Manager/$_" })
    if ($entries.Count -ne $wanted.Count -or @($entries | Where-Object { $_ -notin $wanted }).Count -gt 0) {
        throw "Release ZIP contents are not exactly the expected three files."
    }
} finally {
    $archive.Dispose()
}

$hash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -LiteralPath $hashPath -Value "$hash  $(Split-Path -Leaf $zipPath)" -Encoding Ascii -NoNewline

Write-Host "Built and tested $exe"
Write-Host "Version: $($metadata.FileVersion); author: $($metadata.CompanyName)"
Write-Host "Release folder: $bundle"
Write-Host "Release ZIP: $zipPath"
Write-Host "SHA-256: $hash"
