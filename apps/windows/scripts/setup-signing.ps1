# Prepares Windows code signing for release-windows.yml (Azure Artifact Signing). Run only when the
# repository variable WINDOWS_SIGNING is on. It:
#   - checks the account settings (repository variables, not secrets: none of them is a credential),
#   - finds signtool (Windows SDK) and the .NET 10 runtime the dlib needs,
#   - fetches Microsoft's signing dlib (Microsoft.ArtifactSigning.Client), pinned and hash-checked on every run,
#   - writes the dlib's metadata.json and a Tauri config overlay that sets bundle.windows.signCommand,
#   - exports WIN_SIGN_* for sign-file.ps1 and WIN_SIGN_CONFIG for the build steps.
# Setup steps for the Azure side: docs/windows-signing.md.
$ErrorActionPreference = 'Stop'

$DlibVersion = '1.0.151'
$DlibSha256 = '35375a4bc4e1102da729fc3d8d9925f774c3baae6b8b7ff6398d948ca9ab0d8a'
# Also update $DlibFolderDigest in sign-file.ps1 (the unpacked bin\x64 folder).

foreach ($name in 'AZURE_SIGNING_ENDPOINT', 'AZURE_SIGNING_ACCOUNT', 'AZURE_SIGNING_PROFILE', 'AZURE_CLIENT_ID', 'AZURE_TENANT_ID') {
  if (-not [Environment]::GetEnvironmentVariable($name)) { throw "WINDOWS_SIGNING is on but the repository variable $name is not set" }
}
if ($env:AZURE_SIGNING_ENDPOINT -notmatch '^https://[a-z0-9]+\.codesigning\.azure\.net/?$') {
  throw "AZURE_SIGNING_ENDPOINT is not an Artifact Signing endpoint: $env:AZURE_SIGNING_ENDPOINT"
}
if (-not $env:ACTIONS_ID_TOKEN_REQUEST_URL) { throw "No GitHub OIDC token available: the job needs permissions: id-token: write" }

# signtool: the newest x64 one in the Windows SDK.
$kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
$signtool = Get-ChildItem -Path "$kits\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
  Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
if (-not $signtool) { throw "signtool.exe isn't installed on this runner: winget install Microsoft.WindowsSDK.10.0.26100" }
Write-Host "signtool: $($signtool.FullName)"

# .NET 10 runtime (x64), which the dlib runs on.
$dotnet = Join-Path $env:ProgramFiles 'dotnet\dotnet.exe'
$runtimes = if (Test-Path $dotnet) { & $dotnet --list-runtimes } else { @() }
if (-not ($runtimes | Where-Object { $_ -match '^Microsoft\.NETCore\.App 1[0-9]\.' })) {
  throw ".NET 10 runtime (x64) isn't installed on this runner: winget install Microsoft.DotNet.Runtime.10"
}

# The dlib package is cached beside this runner instance's _work directory, but other jobs on this machine
# can write there, so its hash is checked on every run and it is unpacked fresh into this job's RUNNER_TEMP.
$root = Split-Path -Parent (Split-Path -Parent $env:RUNNER_TEMP)
$cacheDir = Join-Path $root 'artifact-signing'
$pkg = Join-Path $cacheDir "microsoft.artifactsigning.client.$DlibVersion.nupkg"
function Get-Sha([string]$path) { if (Test-Path $path) { (Get-FileHash -Algorithm SHA256 $path).Hash.ToLower() } }
if ((Get-Sha $pkg) -ne $DlibSha256) {
  New-Item -ItemType Directory -Force $cacheDir | Out-Null
  $url = "https://api.nuget.org/v3-flatcontainer/microsoft.artifactsigning.client/$DlibVersion/microsoft.artifactsigning.client.$DlibVersion.nupkg"
  Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $pkg
  $got = Get-Sha $pkg
  if ($got -ne $DlibSha256) { Remove-Item $pkg; throw "Microsoft.ArtifactSigning.Client $DlibVersion has SHA-256 $got, expected $DlibSha256" }
}
$dlibDir = Join-Path $env:RUNNER_TEMP 'artifact-signing'
if (Test-Path $dlibDir) { Remove-Item -Recurse -Force $dlibDir }
$zip = Join-Path $env:RUNNER_TEMP 'artifact-signing.zip'
Copy-Item $pkg $zip
if ((Get-Sha $zip) -ne $DlibSha256) { throw "The dlib package changed while it was being copied" }
Expand-Archive -Path $zip -DestinationPath $dlibDir
Remove-Item $zip
$dlib = Join-Path $dlibDir 'bin\x64\Azure.CodeSigning.Dlib.dll'
if (-not (Test-Path $dlib)) { throw "The dlib package has no bin\x64\Azure.CodeSigning.Dlib.dll" }
Write-Host "dlib: $dlib"

# Only the workload identity (GitHub OIDC) may sign, never a credential left on the machine.
$metadata = Join-Path $env:RUNNER_TEMP 'artifact-signing-metadata.json'
@{
  Endpoint               = $env:AZURE_SIGNING_ENDPOINT.TrimEnd('/')
  CodeSigningAccountName = $env:AZURE_SIGNING_ACCOUNT
  CertificateProfileName = $env:AZURE_SIGNING_PROFILE
  ExcludeCredentials     = @(
    'ManagedIdentityCredential', 'SharedTokenCacheCredential', 'VisualStudioCredential', 'VisualStudioCodeCredential',
    'AzureCliCredential', 'AzurePowerShellCredential', 'AzureDeveloperCliCredential', 'InteractiveBrowserCredential'
  )
} | ConvertTo-Json | Set-Content -Encoding ascii $metadata

# The Tauri overlay. Forward slashes: Tauri quotes this command into the NSIS uninstaller script, where
# backslashes would be escaped.
$script = (Resolve-Path (Join-Path $PSScriptRoot 'sign-file.ps1')).Path -replace '\\', '/'
$overlay = Join-Path $env:RUNNER_TEMP 'tauri.sign.conf.json'
@{
  bundle = @{
    windows = @{
      signCommand = @{
        cmd  = 'powershell'
        args = @('-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', $script, '%1')
      }
    }
  }
} | ConvertTo-Json -Depth 6 | Set-Content -Encoding ascii $overlay

"WIN_SIGN_SIGNTOOL=$($signtool.FullName)" | Out-File -Append -Encoding utf8 $env:GITHUB_ENV
"WIN_SIGN_DLIB=$dlib" | Out-File -Append -Encoding utf8 $env:GITHUB_ENV
"WIN_SIGN_METADATA=$metadata" | Out-File -Append -Encoding utf8 $env:GITHUB_ENV
"WIN_SIGN_CONFIG=$overlay" | Out-File -Append -Encoding utf8 $env:GITHUB_ENV
Write-Host "Signing is on: $env:AZURE_SIGNING_ACCOUNT / $env:AZURE_SIGNING_PROFILE at $env:AZURE_SIGNING_ENDPOINT"
