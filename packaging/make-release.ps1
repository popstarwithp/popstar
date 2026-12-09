# Assembles a popstar release zip from this repository's packaging files, a release build in
# target\, and the third-party runtime binaries of a LarpCity FULL package (not kept in the repository).
#
#   .\packaging\make-release.ps1 -Runtime 'D:\Larp\bin' -Out 'D:\release'
#
# Build first: cargo build --release -p larp (it also compiles target\shader-replace\).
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

$exe = Join-Path $repo 'target\release\larp.exe'
$pdb = Join-Path $repo 'target\release\larp.pdb'
$shaders = Join-Path $repo 'target\shader-replace'
foreach ($p in $exe, $pdb, $shaders) { if (-not (Test-Path -LiteralPath $p)) { throw "missing $p; run cargo build --release -p larp" } }
$runtimeItems = 'D3D12', 'dlss', 'fsr', 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll'
foreach ($r in $runtimeItems) { if (-not (Test-Path -LiteralPath (Join-Path $Runtime $r))) { throw "missing $r in $Runtime" } }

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

# The build
Copy-Item -LiteralPath $exe, $pdb -Destination $bin
Copy-Item -LiteralPath $shaders -Destination $bin -Recurse

# Third-party runtime binaries
foreach ($r in $runtimeItems) { Copy-Item -LiteralPath (Join-Path $Runtime $r) -Destination $bin -Recurse }

$exeHash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
@(
    "popstar $Version - Windows (FULL)"
    'Not an official LarpCity build. Fork of https://github.com/larpcity/larp.'
    "Source: https://github.com/popstarwithp/popstar  commit $commit"
    'Profile: cargo build --release -p larp'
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
