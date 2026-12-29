# Stage the Windows x64 beta for review

Use the [installation and recovery guide](DISTRIBUTION.md) for the target machines. This procedure prepares a private review folder for the [local package rehearsal](verification/portable.md). Clean installation and owner approval remain separate [release checks](ROADMAP.md#stable-release-checklist).

## Build and inspect one image

Start with a clean checkout of the revision under review. Preserve the bytes of the embedded SVGs, JSON and SQL. Git can [convert line endings](https://git-scm.com/docs/git-config#Documentation/git-config.txt-coreautocrlf) even when the working tree is clean. For a fresh review clone use `git clone --config core.autocrlf=false https://github.com/mezgou/win-prompt`. Check `Get-FileHash .\resources\brand\chatgpt\*.svg -Algorithm SHA256` against the [original hashes](../resources/brand/chatgpt/README.md) before building. Stop on a mismatch.

Run from the checkout root in a fresh PowerShell 7.4+ session with x64 MSVC and Windows SDK tools on PATH. Use trusted Cargo sources and the [pinned Rust toolchain](architecture/08-rust.md#build-contract) with the `x86_64-pc-windows-msvc` host, default target and release flags. Record the commit, tool versions and Windows build in the review.

```powershell
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$work = Join-Path $env:LOCALAPPDATA "WinPrompt-Dev\review-$([guid]::NewGuid())"
$env:CARGO_TARGET_DIR = Join-Path $work 'target'
cargo build --release --locked
.\tools\Check-Version.ps1
$exe = Join-Path $env:CARGO_TARGET_DIR 'release\win-prompt.exe'
dumpbin.exe /nologo /headers /imports $exe
mt.exe -nologo "-inputresource:$exe;#1" "-out:$work\app.manifest"
Get-Content -LiteralPath "$work\app.manifest"
(Get-Item -LiteralPath $exe).VersionInfo |
    Format-List ProductName, OriginalFilename, FileVersion, ProductVersion, FileVersionRaw, ProductVersionRaw
Get-AuthenticodeSignature -LiteralPath $exe
$inspected = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
$inspected
cargo tree --locked -e normal,build
```

For the [0.3.1 source revision](https://github.com/mezgou/win-prompt/commit/6579347c9a37906d1aa0737cf260cc907360854d), expect an unsigned PE32+ x64 Windows GUI image. [Version resources](../resources/windows/WinPrompt.rc) identify WinPrompt, `win-prompt.exe`, file and product strings `0.3.1` and both numeric versions `0.3.1.0`. The [build script](../build.rs) takes the version from [Cargo.toml](../Cargo.toml). Compare resource #1 with the [manifest](../resources/windows/WinPrompt.manifest) for `asInvoker`, `uiAccess=false`, Common Controls 6, PerMonitorV2 and long paths. The [compatibility GUID](https://learn.microsoft.com/en-us/windows/win32/sbscs/application-manifests) alone establishes no minimum build.

### Direct imports

The image has 37 distinct names ignoring case. `kernel32.dll` occurs twice. The delay import directory is empty.

```text
advapi32.dll  bcrypt.dll  bcryptprimitives.dll  combase.dll  comctl32.dll
coremessaging.dll  crypt32.dll  d2d1.dll  d3d11.dll  dwmapi.dll  dwrite.dll
gdi32.dll  kernel32.dll  ktmw32.dll  ntdll.dll  ole32.dll  oleaut32.dll
propsys.dll  shell32.dll  shlwapi.dll  uiautomationcore.dll  user32.dll
windowscodecs.dll  wintrust.dll  wtsapi32.dll
api-ms-win-core-synch-l1-2-0.dll  api-ms-win-core-winrt-l1-1-0.dll
api-ms-win-shcore-scaling-l1-1-1.dll
api-ms-win-crt-heap-l1-1-0.dll     api-ms-win-crt-locale-l1-1-0.dll
api-ms-win-crt-math-l1-1-0.dll     api-ms-win-crt-runtime-l1-1-0.dll
api-ms-win-crt-stdio-l1-1-0.dll    api-ms-win-crt-string-l1-1-0.dll
api-ms-win-crt-time-l1-1-0.dll     api-ms-win-crt-utility-l1-1-0.dll
VCRUNTIME140.dll
```

Windows supplies the system libraries, [API sets](https://learn.microsoft.com/en-us/windows/win32/apiindex/windows-apisets) and Universal CRT. For `VCRUNTIME140.dll`, use the separate [Microsoft x64 v14 runtime](https://aka.ms/vc14/vc_redist.x64.exe) matching or newer than the build tools (MSVC 14.51.36231 for this image). Static inspection cannot establish transitive loading, dynamic lookup, COM or WinRT activation, graphics support or clean-machine startup. Test the lowest intended build and current patched builds with and without the runtime and optional CLI.

### Installation boundaries to verify

- [CLI discovery](../src/platform/process.rs) allows a regular installation or the Codex Desktop junctions from `bin` to `%USERPROFILE%\.codex\packages\standalone\current\bin` and from `current` to a sibling `releases\<name>-x86_64-pc-windows-msvc`. The [publisher check](../src/platform/process/trust.rs) requires cache-only WinVerifyTrust and both signer CN and organization equal to `OpenAI OpCo, LLC`. The [protocol probe](architecture/04-codex.md#compatibility-and-transport) alone cannot establish authenticated compatibility.
- [Optional startup](../src/platform/startup.rs) owns only the exact `WinPrompt` REG_SZ under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. The absolute local path including quotes must fit 260 UTF-16 units. Leave old paths, foreign commands and Windows approval records untouched. Test [settings and index recovery](architecture/06-storage.md) separately from startup. The [DPAPI key](../src/platform/local/key.rs) binds to file and directory identities.

## Account for code and assets

Compare the tree with [Cargo.lock](../Cargo.lock). Of 117 locked entries including WinPrompt, 95 occur in the Windows normal and build graph. The [notice collector](../tools/Collect-Notices.ps1) selects 60 dependencies on [normal edges excluding procedural macros](https://doc.rust-lang.org/cargo/commands/cargo-tree.html). It records their exact versions and license expressions from the locked packages. This is a conservative inventory before linker elimination. The other 34 packages are build tools and macros, including `embed-resource` and `serde_derive`. The remaining 22 are outside this graph, including the test dependency `png`.

| Input | What to review |
| --- | --- |
| Rust and Windows bindings | Include the pinned toolchain's `COPYRIGHT-library.html` with the [Rust license texts](https://rust-lang.org/policies/licenses/). The `windows`, `windows-core`, `windows-future` and `windows-numerics` crates use MIT or Apache-2.0. Windows components stay on the OS. |
| Native code linked into the EXE | `rusqlite` and `libsqlite3-sys` (MIT) bundle [SQLite](https://www.sqlite.org/copyright.html) 3.55.0 (public domain). `zstd` and `zstd-safe` use BSD-3-Clause. Preserve both BSD texts in `zstd-sys` and the [Zstandard 1.6.0 license](https://github.com/meta/zstd/blob/v1.6.0/LICENSE). [BLAKE3](https://github.com/BLAKE3-team/BLAKE3) includes x64 assembly under CC0, Apache-2.0 or Apache-2.0 with LLVM exception. No companion DLLs. |
| Rust code and data | `serde`, `serde_json`, `semver`, `url` and `idna` use MIT or Apache-2.0. Check Zlib for `foldhash`, Mozilla copyrights for both UTF crates and [Unicode-3.0](https://www.unicode.org/license.txt) for ICU4X and data. Jiff (Unlicense or MIT) includes [IANA tzdb](https://www.iana.org/time-zones) 2026f and uses a [CLDR](https://github.com/unicode-org/cldr/blob/main/LICENSE) Windows mapping. |
| Identity and text | The [WinPrompt icon](design/08-identity.md) is embedded as an ICO. The PNG is the design master. [DirectWrite](../src/render/text.rs) uses installed Segoe UI Variable Small, Text and Display with Segoe UI fallback. Keep [font files](https://learn.microsoft.com/en-us/typography/fonts/font-faq) on Windows. |
| Provider and prices | The ChatGPT lockup and OpenAI Blossom SVGs are [compiled in](../src/render/scene/images.rs), as is the 2026-12-27 [catalog](../resources/pricing/standard.json). Its [provenance](../resources/pricing/README.md) records OpenAI Standard text prices, caching assumptions and the Codex 0.180.0 model list. No loose assets or price refresh. |

## Stage exactly five files

Continue in the same shell. Only the EXE runs. Keep the four accompanying documents with it. Review the generated notices against the source licenses, including nested code and data. The collector reads selected text files for this lockfile. Recheck the list for new license and NOTICE files when dependencies change.

```powershell
$notices = .\tools\Collect-Notices.ps1
$rustDocs = Join-Path (rustc --print sysroot) 'share\doc\rust'
$stage = (New-Item -ItemType Directory -Path "$work\package").FullName
Copy-Item -LiteralPath $exe, '.\LICENSE', '.\docs\DISTRIBUTION.md', "$rustDocs\COPYRIGHT-library.html" -Destination $stage
Set-Content -LiteralPath "$stage\THIRD-PARTY-NOTICES.txt" -Value $notices -Encoding utf8
$files = Get-ChildItem -LiteralPath $stage -Force | Sort-Object Name
$expected = 'win-prompt.exe', 'LICENSE', 'DISTRIBUTION.md', 'COPYRIGHT-library.html', 'THIRD-PARTY-NOTICES.txt'
if (Compare-Object $expected $files.Name -CaseSensitive) { throw 'Unexpected package contents.' }
$sums = foreach ($file in $files) {
    $hash = Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256
    if ($file.Name -eq 'win-prompt.exe' -and $hash.Hash -ne $inspected) { throw 'Image changed.' }
    "$($hash.Hash)  $($file.Name)"
}
$sums | Set-Content -LiteralPath "$work\SHA256SUMS" -Encoding ascii
$sums
```

Keep the checksum list outside the folder. Record the exact SHA-256 with the review. A new build can produce different bytes even at the same version. Recompute digests after any rebuild or signing. Never copy a target tree, PDB, trim map, source history, cache, log, profile, credentials, CLI, runtime installer or DLL.

**Before public distribution**, the owner must review the final notices (including CLDR attribution), confirm rights to the catalog, icon and [OpenAI marks](https://openai.com/brand/), and decide on Authenticode signing and a trusted channel for checksums. The [project MIT license](../LICENSE) cannot grant third-party brand rights. If permission for the marks is missing, rebuild without them using the [approved fallback](design/08-identity.md#connected-service) and repeat the affected checks.
