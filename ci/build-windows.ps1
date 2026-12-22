# Windows build for the light folder, on GitLab's Windows runner.
# Mirrors .circleci/config.yml step for step: fetch DeepFilterNet's libDF, run the tests, build with the
# CI stamp, assemble the light folder with the NVDA controller client and onnxruntime.dll, zip it.
#
# The build stamp is "<pipeline id>-<commit sha>", the shape the app parses in jsonlog::commit(), so a
# built exe names its commit in the log. The version number comes from BUILD in app/src/performance.rs.
$ErrorActionPreference = 'Stop'
Set-Location -Path (Split-Path -Parent $PSScriptRoot)   # repository root

$DfnTag = if ($env:DFN_TAG) { $env:DFN_TAG } else { 'v0.5.6' }
$NvdaVersion = if ($env:NVDA_VERSION) { $env:NVDA_VERSION } else { '2026.3.2' }

function Step($name) { Write-Host "=== $name" }

# 1. DeepFilterNet's libDF, which the DPDFNet feature links against.
Step 'Fetch DeepFilterNet libDF'
Invoke-WebRequest -Uri "https://codeload.github.com/Rikorose/DeepFilterNet/zip/refs/tags/$DfnTag" -OutFile dfn.zip -UseBasicParsing
Expand-Archive -LiteralPath dfn.zip -DestinationPath dfn -Force
New-Item -ItemType Directory -Force -Path upstream | Out-Null
$dfnRoot = Get-ChildItem -Path dfn -Directory | Select-Object -First 1
Move-Item -Path (Join-Path $dfnRoot.FullName 'libDF') -Destination upstream/libDF
Write-Host "libDF at upstream/libDF"

# 2. Rust stable. The runner image may not ship it.
Step 'Rust stable'
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue)
if (-not $cargo) {
    Invoke-WebRequest -Uri https://win.rustup.rs/x86_64 -OutFile rustup-init.exe -UseBasicParsing
    .\rustup-init.exe -y --default-toolchain stable --profile minimal
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
}
cargo --version
rustc --version

# 3. A compile check first, so a Windows-only type error costs two minutes instead of a full test run.
Step 'Compile check (windows target, bins and tests)'
Push-Location app
cargo check --bins --tests --examples
if ($LASTEXITCODE -ne 0) { Pop-Location; throw "compile check failed with exit code $LASTEXITCODE" }
Pop-Location

# 4. The ONNX Runtime, before the tests, so the model tests can actually execute a model. Without it
# every ONNX test skips itself and the numbers we report come from somewhere other than the thing that
# ships. Same version and source as the one packaged beside the exe further down.
Step 'onnxruntime.dll for the tests'
$ortVer = if ($env:CLEAR_MIC_ORT_VERSION) { $env:CLEAR_MIC_ORT_VERSION } else { '1.22.0' }
Invoke-WebRequest -Uri "https://github.com/microsoft/onnxruntime/releases/download/v$ortVer/onnxruntime-win-x64-$ortVer.zip" -OutFile ort-test.zip -UseBasicParsing
Expand-Archive -Path ort-test.zip -DestinationPath ort-test -Force
$ortTestDll = Get-ChildItem -Path ort-test -Recurse -Filter onnxruntime.dll | Select-Object -First 1
if (-not $ortTestDll) { throw 'onnxruntime.dll not found in the onnxruntime release zip' }
$env:ORT_DYLIB_PATH = $ortTestDll.FullName
Copy-Item $ortTestDll.FullName app/onnxruntime.dll -Force
Write-Host "onnxruntime for tests: $($ortTestDll.FullName)"

# 5. Tests. The two wall-clock assertions are skipped here for the same reason as on CircleCI: a shared
# VM measures its own load. Everything else runs, including app/tests.
Step 'Tests (full suite: lib, bin and app/tests)'
Push-Location app
cargo test -- --skip real_time_factor_stays_far_below_one --skip post_starve_rewarm_is_shallow_not_the_full_prebuffer
if ($LASTEXITCODE -ne 0) { Pop-Location; throw "tests failed with exit code $LASTEXITCODE" }
Pop-Location

# 4. The release exe, stamped with the commit it was built from.
Step 'Build clear-mic with a stamp that names the commit'
Push-Location app
$sha = (git rev-parse HEAD).Trim()
$stamp = if ($env:CI_PIPELINE_ID) { "$env:CI_PIPELINE_ID-$sha" } else { "local-$sha" }
$env:CLEAR_MIC_BUILD_STAMP = $stamp
Write-Host "build stamp: $stamp"
cargo build --release --bin clear-mic
if ($LASTEXITCODE -ne 0) { Pop-Location; throw "build failed with exit code $LASTEXITCODE" }
Get-Item target/release/clear-mic.exe | Select-Object Name, Length
Pop-Location

# 5. The light folder: exe, NVDA controller client, onnxruntime.dll, the setup scripts, licences.
Step 'Assemble the light folder'
New-Item -ItemType Directory -Force -Path ClearMicLight/licenses/nvda-controller-client | Out-Null
Copy-Item app/target/release/clear-mic.exe ClearMicLight/
Invoke-WebRequest -Uri "https://download.nvaccess.org/releases/$NvdaVersion/nvda_${NvdaVersion}_controllerClient.zip" -OutFile nvda.zip -UseBasicParsing
Expand-Archive -LiteralPath nvda.zip -DestinationPath nvda -Force
$client = Get-ChildItem -Path nvda -Recurse -Filter nvdaControllerClient.dll |
    Where-Object { $_.FullName -match 'x64' } | Select-Object -First 1
if (-not $client) { $client = Get-ChildItem -Path nvda -Recurse -Filter nvdaControllerClient.dll | Select-Object -First 1 }
if (-not $client) { throw 'nvdaControllerClient.dll not found in the NV Access zip' }
Write-Host "controller client: $($client.FullName)"
Copy-Item $client.FullName ClearMicLight/nvdaControllerClient64.dll
$lic = Get-ChildItem -Path nvda -Recurse -Include license*,LICENSE* | Select-Object -First 1
if ($lic) { Copy-Item $lic.FullName ClearMicLight/licenses/nvda-controller-client/LICENSE.txt }
Copy-Item packaging/Setup-ClearMic.cmd, packaging/Setup-ClearMic.ps1, packaging/ClearMic_UserGuide_AR.txt, packaging/README-LIGHT.txt ClearMicLight/

Step 'onnxruntime.dll beside the exe'
$ortVer = '1.22.0'
Invoke-WebRequest -Uri "https://github.com/microsoft/onnxruntime/releases/download/v$ortVer/onnxruntime-win-x64-$ortVer.zip" -OutFile ort.zip -UseBasicParsing
Expand-Archive -LiteralPath ort.zip -DestinationPath ort -Force
$ortDll = Get-ChildItem -Path ort -Recurse -Filter onnxruntime.dll | Select-Object -First 1
if (-not $ortDll) { throw 'onnxruntime.dll not found in the onnxruntime release zip' }
Copy-Item $ortDll.FullName ClearMicLight/onnxruntime.dll
if (Test-Path voice/licenses/LICENSE-onnxruntime.txt) { Copy-Item voice/licenses/LICENSE-onnxruntime.txt ClearMicLight/licenses/ }
if (Test-Path NOTICE-fastenhancer.md) { Copy-Item NOTICE-fastenhancer.md ClearMicLight/licenses/NOTICE-fastenhancer.md }
if (Test-Path NOTICE-dpdfnet.md) { Copy-Item NOTICE-dpdfnet.md ClearMicLight/licenses/NOTICE-dpdfnet.md }
Write-Host "onnxruntime: $($ortDll.FullName)"

# 6. Zip and hashes, so the delivery line has real numbers.
Step 'Zip, checksum, and print the exe hash'
Compress-Archive -Path ClearMicLight/* -DestinationPath clear-mic-light.zip -Force
$zipHash = (Get-FileHash clear-mic-light.zip -Algorithm SHA256).Hash.ToLower()
$exeHash = (Get-FileHash ClearMicLight/clear-mic.exe -Algorithm SHA256).Hash.ToLower()
$dllHash = (Get-FileHash ClearMicLight/onnxruntime.dll -Algorithm SHA256).Hash.ToLower()
Set-Content -Path clear-mic-light.zip.sha256 -Value $zipHash -NoNewline
Write-Host "zip: $zipHash"
Write-Host "exe: $exeHash"
Write-Host "dll: $dllHash"
Write-Host "stamp: $stamp"
Get-Item clear-mic-light.zip, ClearMicLight/clear-mic.exe, ClearMicLight/onnxruntime.dll | Select-Object Name, Length
