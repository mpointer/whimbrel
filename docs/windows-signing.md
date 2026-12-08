# Windows code signing (Azure Artifact Signing)

`release-windows.yml` Authenticode-signs the Windows installers, and everything they carry, when the
repository variable `WINDOWS_SIGNING` is `on`. With it off, releases ship unsigned as before, and the run
summary says so.

## What gets signed, and how

- Tauri runs `bundle.windows.signCommand` on every file it signs. `apps/windows/scripts/setup-signing.ps1`
  writes that setting into a config overlay that is used only when signing is on. Tauri signs:
  - the app;
  - the MCP server sidecar;
  - each `.exe`/`.dll` resource that isn't already signed (llama.cpp, Vulkan). Node is already signed by its publisher;
  - the NSIS plugins;
  - the uninstaller;
  - the installer.
- Tauri's bundler signs the installer, then the CLI writes the updater signature (`.sig`) over it, so the
  updater checks the signed file. `verify-signed.ps1` confirms this order on every run: the release fails
  if a `.sig` is older than its installer.
- `apps/windows/scripts/sign-file.ps1` signs one file. It runs signtool with Microsoft's dlib
  (`Microsoft.ArtifactSigning.Client`, pinned by version and SHA-256 in `setup-signing.ps1`). It adds an
  RFC 3161 timestamp, so signatures stay valid after the short-lived certificate expires.
- Signing in to Azure uses the job's GitHub OIDC token, with no stored secret. `sign-file.ps1` requests a
  fresh token for each file, because a release build runs for hours. The metadata file excludes every
  other credential type, so a login left on the runner can't sign.
- `apps/windows/scripts/verify-signed.ps1` fails the release if any of these isn't signed:
  - the installer;
  - the sidecar;
  - a staged resource;
  - with 7-Zip on the runner, any `.exe`/`.dll` inside the installer.

  If the Arm64 installer fails this check, it's left out of `latest.json`, the same as a failed Arm64 build.

## One-time Azure setup (after identity validation is Completed)

1. **Certificate profile.** In the Artifact Signing account, go to Certificate profiles > Create >
   **Public Trust** and choose the completed identity validation.
2. **App registration.** In Microsoft Entra ID, go to App registrations > New registration
   (`whimbrel-release-signing`, single tenant). Note its **Application (client) ID** and **Directory (tenant) ID**.
3. **Federated credential.** On that app registration, go to Certificates & secrets > Federated credentials > Add >
   **GitHub Actions deploying Azure resources**:
   - Organization and repository: the two parts of `mpointer/kestrel`
   - Entity type: **Environment**, `windows-signing`
   - The numeric IDs it asks for: owner `10164132`, repository `1309376746`

   This repository's OIDC tokens use GitHub's immutable subject (`use_immutable_subject: true` in
   `gh api repos/mpointer/kestrel/actions/oidc/customization/sub`), so the subject must be exactly
   `repo:mpointer@10164132/kestrel@1309376746:environment:windows-signing`. The issuer is
   `https://token.actions.githubusercontent.com` and the audience is `api://AzureADTokenExchange`. If the
   form can't produce that subject, use the **Other issuer** scenario and enter all three values by hand.
4. **Role.** On the certificate profile (or the account), go to Access control (IAM) > Add role assignment >
   **Artifact Signing Certificate Profile Signer**. It may still be listed under the old name, Trusted
   Signing Certificate Profile Signer. Assign it to the app registration from step 2.

5. **GitHub environment.** In the repository's Settings > Environments, open or create `windows-signing`.
   Under Deployment branches and tags, choose **Selected branches and tags**, then add the branch `main`
   and the tag pattern `v*`. Without this, a workflow edited on any branch could ask for a signing token.

## Who can sign: the trust boundary

- The signing token can be requested by any step of the release job. That includes the npm and Cargo
  build code that runs in the same job.
- This is the same trust the job already gives that code: the updater key and the Cloudflare token are
  present in that job too.
- What limits the exposure:
  - the environment's ref rule (step 5);
  - the role, which covers this one certificate profile and nothing else;
  - Azure's record of every signing request;
  - certificates that last three days.
- The signing component (dlib) is checked twice. The downloaded package must match its pinned SHA-256
  every run, and before each file is signed, every file in the unpacked folder must match a digest
  pinned in `sign-file.ps1`.
- The remaining gap: both FEYNMAN runner instances run as the same Windows user, so another job running
  at the same time could read the short-lived token file during the moment it exists. Closing that needs
  a separate Windows user, or a separate runner that takes only the release job.
- Moving signing into a separate job would mean passing each binary out of the build and back again
  between Tauri's signing steps. That isn't worth doing now.

## Runner prerequisites (FEYNMAN)

- Windows SDK signtool: `winget install Microsoft.WindowsSDK.10.0.26100`
- .NET 10 runtime (x64), which the dlib needs: `winget install Microsoft.DotNet.Runtime.10`
- 7-Zip, optional but recommended so the check can look inside the installer: `winget install 7zip.7zip`

`setup-signing.ps1` stops the release with that install hint if signtool or .NET is missing. The runner
service reads the machine-wide installs, so restart the runner service after installing.

## Repository variables (Settings > Secrets and variables > Actions > Variables)

| Variable | Value |
|---|---|
| `AZURE_SIGNING_ENDPOINT` | the account's region endpoint, e.g. `https://eus.codesigning.azure.net` |
| `AZURE_SIGNING_ACCOUNT` | Artifact Signing account name |
| `AZURE_SIGNING_PROFILE` | certificate profile name |
| `AZURE_SIGNING_CLIENT_ID` | app registration's Application (client) ID |
| `AZURE_SIGNING_TENANT_ID` | Directory (tenant) ID |
| `WINDOWS_SIGNING` | `on`, set last |

None of these is a secret: the OIDC token is the credential.

## Rehearsal, before turning signing on

Run **windows-signing-check** from main (Actions > windows-signing-check > Run workflow). It signs a copy of
a Windows program with the real account and checks the signature and timestamp. It builds nothing and
publishes nothing. When it passes, set `WINDOWS_SIGNING` to `on`.

## First signed release

- The run log shows `Signing ... with a custom signing command` for each file, then
  `Installer signed by: CN=...`. The subject is the validated organization name.
- On a Windows PC, right-click the downloaded installer > Properties > Digital Signatures.
  It should show the organization and a timestamp.
- SmartScreen can still warn on the first downloads until the certificate builds reputation.
  That clears with downloads over time; there is no setting for it.

## Troubleshooting

- **403 from signtool.** The endpoint doesn't match the account's region, the role is missing, or the
  account or profile name is wrong.
- **AADSTS70021 / no matching federated identity.** The federated credential's subject doesn't match. It
  must be `repo:mpointer@10164132/kestrel@1309376746:environment:windows-signing`, exactly.
- **To turn signing off,** set `WINDOWS_SIGNING` to anything other than `on`. The next release ships
  unsigned and says so.
