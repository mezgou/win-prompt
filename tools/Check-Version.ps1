# Run after building the release executable. Updating the README alone needs no binary.
[CmdletBinding()]
param(
    [switch]$UpdateReadme
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$manifest = Join-Path $root 'Cargo.toml'
$metadata = cargo metadata --manifest-path $manifest --locked --offline --format-version 1 --no-deps
if ($LASTEXITCODE -ne 0) { throw 'Cannot read the locked Cargo package.' }

$project = $metadata | ConvertFrom-Json
$packages = @($project.packages | Where-Object { $_.manifest_path -eq $manifest })
if ($packages.Count -ne 1 -or $packages[0].name -ne 'win-prompt') {
    throw 'Expected one WinPrompt package in the root manifest.'
}
$version = $packages[0].version
$readme = Join-Path $root 'README.md'
$utf8 = [System.Text.UTF8Encoding]::new($false, $true)
$document = [System.IO.File]::ReadAllText($readme, $utf8)
$label = [regex]'<code>v[0-9][0-9A-Za-z.+-]*</code>'
if ($label.Matches($document).Count -ne 1) { throw 'Expected one README version label.' }

$updated = $label.Replace($document, "<code>v$version</code>")
if ($document -cne $updated) {
    if (-not $UpdateReadme) { throw 'Run Check-Version.ps1 -UpdateReadme to sync the label.' }
    [System.IO.File]::WriteAllText($readme, $updated, $utf8)
}
if ($UpdateReadme) {
    Write-Output "README matches WinPrompt $version."
    return
}

$binary = Join-Path $project.target_directory 'release\win-prompt.exe'
$info = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($binary)
$expected = ($version -split '[-+]', 2)[0] + '.0'
$file = $info.FileMajorPart, $info.FileMinorPart, $info.FileBuildPart, $info.FilePrivatePart
$product = $info.ProductMajorPart, $info.ProductMinorPart, $info.ProductBuildPart, $info.ProductPrivatePart
if ($info.ProductName -cne 'WinPrompt' -or $info.OriginalFilename -cne 'win-prompt.exe' -or
    $info.FileVersion -cne $version -or $info.ProductVersion -cne $version -or
    ($file -join '.') -ne $expected -or ($product -join '.') -ne $expected) {
    throw "Rebuild and check the Windows version resources for WinPrompt $version."
}
Write-Output "README and Windows file and product versions match WinPrompt $version."
