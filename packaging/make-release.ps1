# Builds larp for release and assembles a popstar release zip from this repository's packaging files,
# that build, and the third-party runtime binaries of a LarpCity FULL package (not kept in the repository).
#
#   .\packaging\make-release.ps1 -Runtime 'D:\Larp\bin' -Out 'D:\release'
#
# The build (cargo build --release -p larp, into target\package\) leaves the builder's folders out of
# larp.exe: paths under the user profile, cargo's and rustup's homes and the repository are written as
# `profile`, `cargo`, `rustup` and `popstar`, and the exe names its pdb without a folder. The pdb is not
# packaged: the linker writes those folders into it. The script refuses a zip whose exe still holds the
# user profile's path or the user name.
param(
    [Parameter(Mandatory)] [string] $Runtime,
    [Parameter(Mandatory)] [string] $Out,
    [string] $Version = (Get-Date -Format 'yyyy.MM.dd')
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

Push-Location $repo
try {
    $dirty = git status --porcelain --untracked-files=no
    if ($dirty) { throw "uncommitted changes to tracked files; commit or stash them first:`n$($dirty -join "`n")" }
    $commit = git rev-parse --short HEAD
} finally { Pop-Location }

$runtimeItems = 'D3D12', 'dlss', 'fsr', 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll'
foreach ($r in $runtimeItems) { if (-not (Test-Path -LiteralPath (Join-Path $Runtime $r))) { throw "missing $r in $Runtime" } }

# The build, with the builder's folders remapped
$profileDir = $env:USERPROFILE
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $profileDir '.cargo' }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $profileDir '.rustup' }
# Most specific first: rustc applies the last matching prefix.
$flags = @(
    "--remap-path-prefix=$profileDir=profile"
    "--remap-path-prefix=$repo=popstar"
    "--remap-path-prefix=$rustupHome=rustup"
    "--remap-path-prefix=$cargoHome=cargo"
    '-C', 'link-arg=/PDBALTPATH:%_PDB%'
)
$target = Join-Path $repo 'target\package'
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1f
$env:CARGO_TARGET_DIR = $target
Push-Location $repo
try {
    cargo build --release -p larp
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
    Remove-Item env:CARGO_ENCODED_RUSTFLAGS, env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
}
$exe = Join-Path $target 'release\larp.exe'
# (The build writes the replacement shaders to the repository's target\, whatever the target folder.)
$shaders = Join-Path $repo 'target\shader-replace'
foreach ($p in $exe, $shaders) { if (-not (Test-Path -LiteralPath $p)) { throw "missing $p after the build" } }

# The exe must not name the builder
$text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
foreach ($s in @($profileDir, $env:USERNAME) | Where-Object { $_ }) {
    if ($text.IndexOf($s, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw "larp.exe still holds '$s'; not packaged" }
}

$stage = Join-Path ([IO.Path]::GetTempPath()) "popstar-release-$commit"
if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
$larp = Join-Path $stage 'Larp'
$bin = Join-Path $larp 'bin'
New-Item -ItemType Directory -Force -Path $bin, (Join-Path $larp 'third-party') | Out-Null

# The repository's files
Copy-Item -Path (Join-Path $repo 'packaging\Larp\*') -Destination $larp -Recurse -Force
Copy-Item -LiteralPath (Join-Path $repo 'docs\launchers\2b-Optional-Defender-Exclusion-RunAsAdmin.bat') -Destination $larp
Copy-Item -LiteralPath (Join-Path $repo 'docs\controls.example.ini') -Destination $larp
Copy-Item -LiteralPath (Join-Path $repo 'README.md') -Destination $larp
Copy-Item -LiteralPath (Join-Path $repo 'CHANGELOG.md') -Destination $larp
Copy-Item -LiteralPath (Join-Path $repo 'packaging\RELEASE_NOTES.md') -Destination $larp
Copy-Item -LiteralPath (Join-Path $repo 'LICENSE') -Destination (Join-Path $larp 'LICENSE.txt')
Copy-Item -LiteralPath (Join-Path $repo 'third-party\libdeflate-1.27\COPYING') -Destination (Join-Path $larp 'third-party\libdeflate-COPYING.txt')
$readme = Join-Path $larp 'README.txt'
(Get-Content -LiteralPath $readme -Raw).Replace('{VERSION}', $Version).Replace('{COMMIT}', $commit) |
    Set-Content -LiteralPath $readme -NoNewline

# The build (no pdb)
Copy-Item -LiteralPath $exe -Destination $bin
Copy-Item -LiteralPath $shaders -Destination $bin -Recurse

# Third-party runtime binaries
foreach ($r in $runtimeItems) { Copy-Item -LiteralPath (Join-Path $Runtime $r) -Destination $bin -Recurse }

$exeHash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
@(
    "popstar $Version - Windows (FULL)"
    'Not an official LarpCity build. Fork of https://github.com/larpcity/larp.'
    "Source: https://github.com/popstarwithp/popstar  commit $commit"
    'Profile: cargo build --release -p larp (builder paths remapped, pdb not included)'
    "larp.exe SHA-256: $exeHash"
) | Set-Content -LiteralPath (Join-Path $larp 'BUILD.txt')

New-Item -ItemType Directory -Force -Path $Out | Out-Null
$zip = Join-Path $Out "popstar-$Version-$commit.zip"
if (Test-Path -LiteralPath $zip) { throw "$zip exists already" }
Compress-Archive -Path $larp -DestinationPath $zip
Remove-Item -LiteralPath $stage -Recurse -Force

Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::OpenRead($zip)
$files = ($archive.Entries | Where-Object { $_.Name }).Count
$archive.Dispose()
Write-Host $zip
Write-Host "files: $files"
Write-Host "SHA-256: $((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash)"
