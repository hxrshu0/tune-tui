$ErrorActionPreference = 'Stop'

$repository = 'https://github.com/hxrshu0/tune-tui'
$commitApiUrl = 'https://api.github.com/repos/hxrshu0/tune-tui/commits/main'

foreach ($commandName in @('cargo', 'rustc', 'yt-dlp', 'mpv', 'curl.exe')) {
    if (-not (Get-Command $commandName -ErrorAction SilentlyContinue)) {
        if ($commandName -in @('cargo', 'rustc')) {
            throw "Rust is required. Install it from https://rustup.rs, then run this installer again."
        }
        if ($commandName -eq 'curl.exe') {
            Write-Warning 'curl.exe was not found. The player can still run, but thumbnail downloads may fail.'
            continue
        }
        throw "Required command '$commandName' was not found. Install it and add it to PATH, then run this installer again."
    }
}

$temporaryDirectory = Join-Path ([System.IO.Path]::GetTempPath()) ("tune-tui-install-{0}" -f [guid]::NewGuid())
$archivePath = Join-Path $temporaryDirectory 'source.zip'
$extractPath = Join-Path $temporaryDirectory 'source'
$previousBuildCommit = $env:TUNE_TUI_BUILD_COMMIT

try {
    New-Item -ItemType Directory -Path $extractPath -Force | Out-Null
    $commit = Invoke-RestMethod -Uri $commitApiUrl -Headers @{ Accept = 'application/vnd.github+json' }
    if (-not $commit.sha) {
        throw 'GitHub did not return a commit ID.'
    }
    $archiveUrl = "$repository/archive/$($commit.sha).zip"
    Write-Host 'Downloading Tune TUI source...'
    Invoke-WebRequest -Uri $archiveUrl -OutFile $archivePath
    Expand-Archive -Path $archivePath -DestinationPath $extractPath -Force

    $sourceRoot = Get-ChildItem -Path $extractPath -Directory | Select-Object -First 1
    if (-not $sourceRoot) {
        throw 'The downloaded archive is empty.'
    }

    $projectPath = Join-Path $sourceRoot.FullName 'rust-player'
    if (-not (Test-Path (Join-Path $projectPath 'Cargo.toml'))) {
        $projectPath = $sourceRoot.FullName
    }
    if (-not (Test-Path (Join-Path $projectPath 'Cargo.toml'))) {
        throw 'The downloaded archive does not contain the Tune TUI Rust project.'
    }

    Write-Host 'Building and installing Tune TUI...'
    $env:TUNE_TUI_BUILD_COMMIT = $commit.sha
    & cargo install --path $projectPath --locked --force
    if ($LASTEXITCODE -ne 0) {
        throw "cargo install failed with exit code $LASTEXITCODE."
    }

    Write-Host 'Tune TUI is installed. Run it with: tune-tui'
    Write-Host 'If the command is not found, add your Cargo bin directory to PATH (usually %USERPROFILE%\.cargo\bin).'
}
finally {
    if ($null -eq $previousBuildCommit) {
        Remove-Item Env:TUNE_TUI_BUILD_COMMIT -ErrorAction SilentlyContinue
    }
    else {
        $env:TUNE_TUI_BUILD_COMMIT = $previousBuildCommit
    }
    if (Test-Path $temporaryDirectory) {
        Remove-Item -Path $temporaryDirectory -Recurse -Force
    }
}
