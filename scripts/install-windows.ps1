$ErrorActionPreference = "Stop"

$RepoUrl = "https://github.com/Vider06/GitRun.git"
$InstallDir = if ($env:GITRUN_INSTALL_DIR) { $env:GITRUN_INSTALL_DIR } else { Join-Path $HOME ".gitrun" }
$ConfigDir = Join-Path $InstallDir "config"
$EnvFile = Join-Path $ConfigDir "gitrun.env"
$ComposeFile = Join-Path $InstallDir "docker-compose.yml"

function Assert-LastExitCode {
    param([string]$Operation)

    if ($LASTEXITCODE -ne 0) {
        throw "$Operation failed with exit code $LASTEXITCODE."
    }
}

if (-not (Get-Command winget -ErrorAction SilentlyContinue)) {
    throw "winget is required for automatic dependency installation."
}

if (-not (Get-Command docker -ErrorAction SilentlyContinue)) {
    winget install --id Docker.DockerDesktop --exact --accept-package-agreements --accept-source-agreements
    Assert-LastExitCode "Docker Desktop installation"
}

if (-not (Get-Command git -ErrorAction SilentlyContinue)) {
    winget install --id Git.Git --exact --accept-package-agreements --accept-source-agreements
    Assert-LastExitCode "Git installation"
}

if (-not (Get-Command docker -ErrorAction SilentlyContinue)) {
    throw "Docker is still unavailable after installation. Restart PowerShell and run the installer again."
}

if (-not (Get-Command git -ErrorAction SilentlyContinue)) {
    throw "Git is still unavailable after installation. Restart PowerShell and run the installer again."
}

$ready = $false
for ($i = 0; $i -lt 60; $i++) {
    try {
        docker info | Out-Null
        if ($LASTEXITCODE -eq 0) {
            $ready = $true
            break
        }
    }
    catch {
        # Docker CLI can return a native non-zero exit code without throwing.
    }
    Start-Sleep -Seconds 2
}

if (-not $ready) {
    $exe = Join-Path $env:ProgramFiles "Docker\Docker\Docker Desktop.exe"
    if (Test-Path $exe) {
        Start-Process $exe
    }
    for ($i = 0; $i -lt 60; $i++) {
        try {
            docker info | Out-Null
            if ($LASTEXITCODE -eq 0) {
                $ready = $true
                break
            }
        }
        catch {
            # Keep waiting for Docker Desktop to finish starting.
        }
        Start-Sleep -Seconds 2
    }
}

if (-not $ready) {
    throw "Docker Desktop is not running."
}

docker compose version | Out-Null
Assert-LastExitCode "Docker Compose check"

if (Test-Path (Join-Path $InstallDir ".git")) {
    git -C $InstallDir remote get-url origin | Out-Null
    Assert-LastExitCode "Git repository check"

    $origin = git -C $InstallDir remote get-url origin
    Assert-LastExitCode "Git repository origin lookup"
    if ($origin.TrimEnd("/") -ne $RepoUrl.TrimEnd("/")) {
        throw "Existing GitRun checkout has an unexpected origin: $origin"
    }

    git -C $InstallDir pull --ff-only
    Assert-LastExitCode "GitRun source update"
}
else {
    if (Test-Path $InstallDir) {
        $entries = @(Get-ChildItem -LiteralPath $InstallDir -Force)
        if ($entries.Count -gt 0) {
            throw "Install directory exists and is not a GitRun checkout: $InstallDir"
        }
    }
    else {
        New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    }

    git clone $RepoUrl $InstallDir
    Assert-LastExitCode "GitRun source checkout"
}

if (-not (Test-Path $ComposeFile)) {
    throw "GitRun checkout is incomplete; docker-compose.yml was not found at $ComposeFile."
}

New-Item -ItemType Directory -Force -Path $ConfigDir | Out-Null

function New-RestrictedFileSystemSecurity {
    $identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
    $security = New-Object System.Security.AccessControl.FileSecurity
    $security.SetAccessRuleProtection($true, $false)
    $principals = @(
        $identity.User,
        [System.Security.Principal.SecurityIdentifier]::new('S-1-5-18'),
        [System.Security.Principal.SecurityIdentifier]::new('S-1-5-32-544')
    )
    foreach ($principal in $principals) {
        $rule = [System.Security.AccessControl.FileSystemAccessRule]::new(
            $principal,
            [System.Security.AccessControl.FileSystemRights]::FullControl,
            [System.Security.AccessControl.AccessControlType]::Allow
        )
        [void]$security.AddAccessRule($rule)
    }
    $security.SetOwner($identity.User)
    return $security
}

function Set-RestrictedFileSystemAcl {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path,
        [switch]$Directory
    )

    $acl = Get-Acl -LiteralPath $Path
    # Protect the DACL and discard inherited entries, then explicitly remove
    # every remaining ACE. Replacing only our three grants would preserve
    # unrelated explicit inheritable permissions from a preexisting directory.
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($rule in @($acl.Access)) {
        [void]$acl.RemoveAccessRuleSpecific($rule)
    }

    $identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
    $principals = @(
        $identity.User,
        [System.Security.Principal.SecurityIdentifier]::new('S-1-5-18'),
        [System.Security.Principal.SecurityIdentifier]::new('S-1-5-32-544')
    )
    $inheritance = [System.Security.AccessControl.InheritanceFlags]::None
    if ($Directory) {
        $inheritance = [System.Security.AccessControl.InheritanceFlags]::ContainerInherit -bor
            [System.Security.AccessControl.InheritanceFlags]::ObjectInherit
    }
    foreach ($principal in $principals) {
        $rule = [System.Security.AccessControl.FileSystemAccessRule]::new(
            $principal,
            [System.Security.AccessControl.FileSystemRights]::FullControl,
            $inheritance,
            [System.Security.AccessControl.PropagationFlags]::None,
            [System.Security.AccessControl.AccessControlType]::Allow
        )
        [void]$acl.AddAccessRule($rule)
    }
    $acl.SetOwner($identity.User)
    Set-Acl -LiteralPath $Path -AclObject $acl

    $verified = Get-Acl -LiteralPath $Path
    if (-not $verified.AreAccessRulesProtected) {
        throw "DACL protection was not retained for $Path."
    }
    $allowed = @($principals | ForEach-Object { $_.Value })
    foreach ($rule in @($verified.Access)) {
        if ($rule.AccessControlType -ne [System.Security.AccessControl.AccessControlType]::Allow -or
            $rule.IdentityReference.Translate([System.Security.Principal.SecurityIdentifier]).Value -notin $allowed) {
            throw "Unexpected access rule remains on $Path."
        }
    }
}

Set-RestrictedFileSystemAcl -Path $ConfigDir -Directory

if (-not (Test-Path $EnvFile)) {
    Copy-Item (Join-Path $InstallDir "config\config.example.env") $EnvFile
}

$token = Read-Host "GitHub token" -AsSecureString
$repos = Read-Host "Repositories (comma separated)"

if ([string]::IsNullOrWhiteSpace($repos)) {
    throw "At least one repository is required."
}

$tokenPtr = [IntPtr]::Zero
try {
    $tokenPtr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($token)
    $plainToken = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($tokenPtr)
    if ([string]::IsNullOrWhiteSpace($plainToken)) {
        throw "GitHub token is required."
    }

    $repoList = @($repos.Split(",") |
            ForEach-Object { $_.Trim() } |
            Where-Object { $_ -ne "" })

    if ($repoList.Count -eq 0) {
        throw "At least one repository is required."
    }

    foreach ($repo in $repoList) {
        $repoParts = $repo.Split([char]'/')
        if (
            $repo -notmatch "^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$" -or
            $repoParts[0] -eq "." -or $repoParts[0] -eq ".." -or
            $repoParts[1] -eq "." -or $repoParts[1] -eq ".."
        ) {
            throw "Invalid repository: $repo"
        }

        $parts = $repo.Split("/", 2)
        try {
            $headers = @{
                Accept                 = "application/vnd.github+json"
                Authorization          = "Bearer $plainToken"
                "X-GitHub-Api-Version" = "2026-03-10"
                "User-Agent"           = "GitRun-Windows-Installer"
            }
            Invoke-RestMethod -Uri "https://api.github.com/repos/$($parts[0])/$($parts[1])" -Headers $headers -Method Get -TimeoutSec 20 | Out-Null
        }
        catch {
            throw "GitHub access check failed for $repo. Verify the token and repository permissions."
        }
    }

    $lines = Get-Content -LiteralPath $EnvFile
    $hasTokenKey = $false
    $hasRepositoriesKey = $false
    $updatedLines = foreach ($line in $lines) {
        if ($line -match '^\\s*GITHUB_TOKEN=') {
            $hasTokenKey = $true
            "GITHUB_TOKEN=$plainToken"
        }
        elseif ($line -match '^\\s*GITRUN_REPOSITORIES=') {
            $hasRepositoriesKey = $true
            "GITRUN_REPOSITORIES=$($repoList -join ",")"
        }
        else {
            $line
        }
    }
    # Custom env files may omit either setting; append missing keys instead of
    # silently completing an install with an empty or stale configuration.
    if (-not $hasTokenKey) {
        $updatedLines = @($updatedLines) + "GITHUB_TOKEN=$plainToken"
    }
    if (-not $hasRepositoriesKey) {
        $updatedLines = @($updatedLines) + "GITRUN_REPOSITORIES=$($repoList -join ",")"
    }

    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    $tempEnv = Join-Path $ConfigDir (".gitrun.env.{0}.tmp" -f ([guid]::NewGuid().ToString("N")))
    try {
        # Create the file with its protected DACL atomically. No untrusted
        # account can open an inherited-permission handle between creation
        # and ACL hardening, and no token bytes are written before protection.
        $tempSecurity = New-RestrictedFileSystemSecurity
        $tempHandle = [System.IO.FileStream]::new(
            $tempEnv,
            [System.IO.FileMode]::CreateNew,
            [System.Security.AccessControl.FileSystemRights]::FullControl,
            [System.IO.FileShare]::None,
            4096,
            [System.IO.FileOptions]::None,
            $tempSecurity
        )
        try {
            $writer = New-Object System.IO.StreamWriter($tempHandle, $utf8NoBom)
            try {
                foreach ($line in $updatedLines) { $writer.WriteLine($line) }
            }
            finally { $writer.Dispose() }
        }
        catch {
            $tempHandle.Dispose()
            throw
        }
        Move-Item -LiteralPath $tempEnv -Destination $EnvFile -Force
    }
    finally {
        if (Test-Path -LiteralPath $tempEnv) {
            Remove-Item -LiteralPath $tempEnv -Force
        }
    }
}
finally {
    if ($tokenPtr -ne [IntPtr]::Zero) {
        [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($tokenPtr)
    }
    $plainToken = $null
    $token = $null
}

$state = Join-Path $InstallDir "state"
$logs = Join-Path $InstallDir "logs"
New-Item -ItemType Directory -Force -Path $state, $logs | Out-Null
$env:GITRUN_CONFIG_FILE = $EnvFile
$env:GITRUN_STATE_DIR = $state
$env:GITRUN_LOG_DIR = $logs
$env:GITRUN_DOCKER_SOCKET = "/var/run/docker.sock"

docker compose --env-file $EnvFile -f $ComposeFile config -q
Assert-LastExitCode "GitRun Compose configuration validation"

docker compose --env-file $EnvFile -f $ComposeFile up -d --build
Assert-LastExitCode "GitRun container startup"

$healthy = $false
for ($i = 0; $i -lt 30; $i++) {
    $status = docker inspect --format '{{.State.Health.Status}}' gitrun-manager 2>$null
    if ($LASTEXITCODE -eq 0 -and $status -eq "healthy") {
        $healthy = $true
        break
    }
    Start-Sleep -Seconds 2
}

if (-not $healthy) {
    docker compose --env-file $EnvFile -f $ComposeFile ps
    docker compose --env-file $EnvFile -f $ComposeFile logs --tail 50 gitrun-manager
    throw "GitRun manager did not become healthy."
}

Write-Host "GitRun installed and started."
