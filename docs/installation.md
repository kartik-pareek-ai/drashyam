# Installation

DRASHYAM is available across macOS, Linux, Windows, and Android (Termux).

---

## macOS and Linux

### Homebrew (macOS)

If you have [Homebrew](https://brew.sh/):

```bash
brew tap kartik-pareek-ai/drashyam https://github.com/kartik-pareek-ai/drashyam
brew install drashyam
```

> [!NOTE]
> If Homebrew prompts for tap verification on initial install, run `brew trust kartik-pareek-ai/drashyam`.

### Direct Terminal Script

No package manager required. Open Terminal and run:

```bash
curl -fsSL https://raw.githubusercontent.com/kartik-pareek-ai/drashyam/main/install.sh | bash
```

---

## Windows

### Scoop Package Manager (Recommended)

If you have [Scoop](https://scoop.sh/):

```powershell
scoop bucket add moviebox https://github.com/kartik-pareek-ai/drashyam
scoop install drashyam
```

### Direct PowerShell Script

No package manager required. Open **PowerShell** and run:

```powershell
irm https://raw.githubusercontent.com/kartik-pareek-ai/drashyam/main/install.ps1 | iex
```

> **SmartScreen prompt:** If Windows displays *"Windows protected your PC"*, click **More info** → **Run anyway**.
---

## Android (Termux)

Open Termux and run:

```bash
pkg update && pkg install -y curl tar termux-tools termux-am
curl -fsSL https://raw.githubusercontent.com/kartik-pareek-ai/drashyam/main/install.sh | bash
termux-setup-storage
```

> [!IMPORTANT]
> Video playback on Android launches through your installed external media player (such as VLC, Just Player, or MX Player).
---

## Cargo (Crates.io)

Install directly using Cargo:

```bash
cargo install drashyam --locked
```

---

## Compile from Source

Clone the repository and build the release binary:

```bash
git clone https://github.com/kartik-pareek-ai/drashyam.git
cd DRASHYAM
cargo build --release --locked
```

The compiled binary will be located at `target/release/drashyam`.

---

## Verify Release Integrity

All release assets include cryptographically signed SHA-256 checksums and GitHub provenance attestations:

```bash
sha256sum -c SHA256SUMS --ignore-missing
gh attestation verify <archive-file> -R kartik-pareek-ai/drashyam
```

> **Note for archives signed before the repository rename:** If you are verifying an archive released before the GitHub username change (from `kartikkparik` to `kartik-pareek-ai`), use the following procedure:
>
> 1. Verify the archive with its attestation bundle using the old repository identity:
>    ```bash
>    gh attestation verify <archive-file> -R kartikkparik/drashyam
>    ```
> 2. Retrieve the current repository ID: `gh api repos/kartik-pareek-ai/drashyam --jq .id`
> 3. Retrieve the certificate's source repository ID from the verified attestation result
> 4. Verify both IDs match the archive's certificate claims
>
> Archives signed under the old owner name will not pass the standard verification command. This is expected behavior for pre-rename releases. Always verify the attestation first before comparing repository IDs.

---

## Homebrew Tap Migration

If you installed DRASHYAM via Homebrew before the repository rename, follow these steps to migrate to the new tap:

```bash
# 1. Uninstall the existing formula first
brew uninstall drashyam

# 2. Remove old tap
brew untap kartikkparik/drashyam

# 3. Add new tap
brew tap kartik-pareek-ai/drashyam https://github.com/kartik-pareek-ai/drashyam

# 4. Trust the new tap if prompted
brew trust kartik-pareek-ai/drashyam

# 5. Reinstall from the new tap using fully qualified name
brew install kartik-pareek-ai/drashyam/drashyam
```

Do not use `--force` during this migration. Existing installations will continue to work but may not receive automatic updates from the new repository until you complete this migration.

## Scoop Bucket Migration

If you installed DRASHYAM via Scoop before the repository rename, update your bucket configuration:

```powershell
# Remove old bucket
scoop bucket rm moviebox

# Add new bucket pointing to the new repository
scoop bucket add moviebox https://github.com/kartik-pareek-ai/drashyam

# Update the package
scoop update drashyam
```

Existing Scoop installations may fail to fetch updates if their bucket still points to the old repository URL and the redirect is unavailable.
---

## Uninstallation

### Automated Installer (macOS, Linux, Windows, Android)

Simply re-run your original install command (`curl ... | bash` or `irm ... | iex`). When DRASHYAM is already installed, the installer automatically detects it and displays an interactive menu:

```text
DRASHYAM is already installed.
What would you like to do?
  1) Reinstall / Update to latest version
  2) Uninstall
  3) Cancel
```

Enter `2` to completely remove DRASHYAM from your system.

### Package Managers

```bash
brew uninstall drashyam     # Homebrew (macOS)
scoop uninstall drashyam    # Scoop (Windows)
cargo uninstall drashyam    # Cargo
```
