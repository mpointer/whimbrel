# Signs one file with Azure Artifact Signing (Authenticode). Tauri runs it through bundle.windows.signCommand,
# which setup-signing.ps1 writes only when the repository variable WINDOWS_SIGNING is on. Tauri calls it once
# per file: the app, the MCP server sidecar, each unsigned .exe/.dll resource, the NSIS plugins, the
# uninstaller and the installer, all before it writes the updater signature (.sig) over the signed installer.
#
# Authentication: a fresh GitHub OIDC token on every call, which the dlib's WorkloadIdentityCredential
# exchanges for an Azure token. No stored secret, and a token never outlives the call (a release build runs
# for hours; a GitHub OIDC token lasts minutes).
param([Parameter(Mandatory = $true)][string]$Path)
$ErrorActionPreference = 'Stop'

foreach ($name in 'WIN_SIGN_SIGNTOOL', 'WIN_SIGN_DLIB', 'WIN_SIGN_METADATA', 'AZURE_CLIENT_ID', 'AZURE_TENANT_ID',
                  'ACTIONS_ID_TOKEN_REQUEST_URL', 'ACTIONS_ID_TOKEN_REQUEST_TOKEN', 'RUNNER_TEMP') {
  if (-not [Environment]::GetEnvironmentVariable($name)) {
    throw "sign-file: $name is not set (the job needs id-token: write and setup-signing.ps1 must have run)"
  }
}
if (-not (Test-Path -LiteralPath $Path)) { throw "sign-file: no such file: $Path" }

# The dlib folder must be exactly what Microsoft.ArtifactSigning.Client 1.0.151 ships: every file's SHA-256,
# as "name sha256" lines in ordinal order, hashed together. Checked before every signing call, because other
# jobs on this runner machine run as the same Windows user and could change the unpacked files after setup.
# Update with $DlibVersion in setup-signing.ps1.
$DlibFolderDigest = 'eb045bba1ec93bff0faf5d833b1366750379a948431254281a2b4dc3f12f12ae'
$dlibBin = Split-Path -Parent $env:WIN_SIGN_DLIB
# Every entry, hidden ones and subfolders included: a folder counts as "name/ dir", so an added folder or
# file changes the digest too.
$lines = [string[]]@(Get-ChildItem -LiteralPath $dlibBin -Recurse -Force | ForEach-Object {
  $rel = $_.FullName.Substring($dlibBin.Length + 1) -replace '\\', '/'
  if ($_.PSIsContainer) { "$rel/ dir" } else { "$rel $((Get-FileHash -Algorithm SHA256 -LiteralPath $_.FullName).Hash.ToLower())" }
})
[Array]::Sort($lines, [StringComparer]::Ordinal)
$sha = [System.Security.Cryptography.SHA256]::Create()
$folderDigest = -join ($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($lines -join "`n")) | ForEach-Object { $_.ToString('x2') })
if ($folderDigest -ne $DlibFolderDigest) { throw "sign-file: the signing dlib folder $dlibBin has changed (digest $folderDigest)" }

# Up to three tries: one dropped connection to Azure or the timestamp server shouldn't cost a two-hour release.
for ($try = 1; $try -le 3; $try++) {
  $request = "$env:ACTIONS_ID_TOKEN_REQUEST_URL&audience=api://AzureADTokenExchange"
  $token = (Invoke-RestMethod -Uri $request -Headers @{ Authorization = "Bearer $env:ACTIONS_ID_TOKEN_REQUEST_TOKEN" }).value
  if (-not $token) { throw "sign-file: GitHub returned no OIDC token" }
  $tokenFile = Join-Path $env:RUNNER_TEMP 'azure-federated-token'
  Set-Content -NoNewline -Encoding ascii -LiteralPath $tokenFile -Value $token
  $env:AZURE_FEDERATED_TOKEN_FILE = $tokenFile

  # The timestamp keeps the signature valid after the short-lived certificate expires.
  & $env:WIN_SIGN_SIGNTOOL sign /v /fd SHA256 /tr http://timestamp.acs.microsoft.com /td SHA256 `
    /dlib $env:WIN_SIGN_DLIB /dmdf $env:WIN_SIGN_METADATA $Path
  $code = $LASTEXITCODE
  Remove-Item -ErrorAction SilentlyContinue -LiteralPath $tokenFile
  if ($code -eq 0) { exit 0 }
  Write-Host "sign-file: signtool failed ($code) for $Path, try $try of 3"
  if ($try -lt 3) { Start-Sleep -Seconds (15 * $try) }
}
throw "sign-file: signtool failed 3 times for $Path"
