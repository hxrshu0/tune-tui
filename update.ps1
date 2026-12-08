$ErrorActionPreference = 'Stop'

$installerUrl = 'https://raw.githubusercontent.com/hxrshu0/tune-tui/main/install.ps1'
$installerScript = Invoke-RestMethod -Uri $installerUrl
Invoke-Expression $installerScript
