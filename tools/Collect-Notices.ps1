# Emit a review copy of the x64 dependency notices. See docs/STAGING.md.
$ErrorActionPreference = 'Stop'

function Read-NoticeText([string]$Path) {
    $file = Get-Item -LiteralPath $Path -Force
    if ($file.PSIsContainer -or $file.LinkType -or !$file.Length) {
        throw "Expected a nonempty regular file at $Path."
    }
    Get-Content -LiteralPath $file.FullName -Raw -Encoding utf8
}

$manifest = Join-Path (Split-Path -Parent $PSScriptRoot) 'Cargo.toml'
$target = 'x86_64-pc-windows-msvc'
$metadata = cargo metadata --manifest-path $manifest --locked --format-version 1 --filter-platform $target
if ($LASTEXITCODE -ne 0) { throw 'Cannot locate the locked packages.' }
$packages = ($metadata | ConvertFrom-Json).packages

# Exclude the workspace path, build tools, tests and procedural macros.
$tree = cargo tree --manifest-path $manifest --locked --target $target -e normal,no-proc-macro --prefix none
if ($LASTEXITCODE -ne 0 -or $tree.Count -lt 2) { throw 'Cannot read the x64 dependency tree.' }
$keys = ($tree | Select-Object -Skip 1) -replace ' \(\*\)$', '' | Sort-Object -Unique

$sysroot = rustc --print sysroot
if ($LASTEXITCODE -ne 0) { throw 'Cannot locate the Rust toolchain.' }
$rust = Join-Path $sysroot 'share\doc\rust\licenses'
'WinPrompt is independent. The ChatGPT logo and OpenAI Blossom belong to OpenAI (https://openai.com/brand/).'
'Cost estimates use OpenAI Standard text prices (https://developers.openai.com/api/docs/pricing.md).'
''
'Rust standard library (see also COPYRIGHT-library.html)'
'Copyright The Rust Project Developers (https://thanks.rust-lang.org)'
Read-NoticeText "$rust\MIT.txt"
Read-NoticeText "$rust\Apache-2.0.txt"
Read-NoticeText "$rust\Unicode-3.0.txt"

# Only the reviewed text files, never a whole registry directory or a backup.
$names = @(
    'LICENSE', 'LICENSE-MIT', 'LICENSE-APACHE', 'license-apache-2.0', 'LICENSE-MIT0',
    'LICENSE-CC0', 'LICENSE_A2', 'LICENSE_A2LLVM', 'LICENSE_CC0',
    'LICENSE.BSD-2-Clause', 'LICENSE.BSD-3-Clause', 'COPYRIGHT', 'COPYING', 'UNLICENSE'
)

foreach ($key in $keys) {
    $match = @($packages | Where-Object { "$($_.name) v$($_.version)" -ceq $key })
    if ($match.Count -ne 1 -or $match[0].source -ne 'registry+https://github.com/rust-lang/crates.io-index' -or
        !$match[0].license -or $match[0].license_file) {
        throw "Review the source and license for $key."
    }

    $package = $match[0]
    $root = Split-Path -Parent $package.manifest_path
    $files = Get-ChildItem -LiteralPath $root -File |
        Where-Object Name -Match '^(LICEN[CS]E|COPYRIGHT|COPYING|UNLICENSE|NOTICE)' |
        Sort-Object Name
    if ($files | Where-Object Name -NotIn $names) { throw "Review new notice files for $key." }
    if (!($files.Name -match '^LICENSE')) { throw "Missing license text for $key." }

    "=== $key ($($package.license)) ==="
    foreach ($file in $files) {
        "--- $($file.Name) ---"
        Read-NoticeText $file.FullName
    }

    switch ($package.name) {
        'arrayvec' { 'src/char.rs: Copyright 2012-2016 The Rust Project Developers' }
        'jiff' { 'Windows time zone mapping from Unicode CLDR (https://github.com/unicode-org/cldr/blob/main/LICENSE)' }
        'jiff-tzdb' { 'Time zone data from IANA (https://www.iana.org/time-zones)' }
        'libsqlite3-sys' { 'Bundled SQLite is in the public domain (https://www.sqlite.org/copyright.html).' }
        'zstd-sys' {
            '--- zstd/LICENSE ---'
            Read-NoticeText "$root\zstd\LICENSE"
            'xxhash.h: Copyright (c) Yann Collet - Meta Platforms, Inc'
            'threading.h: Copyright (c) 2016 Tino Reichardt. All rights reserved.'
        }
    }
}
