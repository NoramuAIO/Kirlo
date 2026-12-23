# Requires PowerShell 5.1/7+ and WinGet. Does not install or execute Kirlo.
[CmdletBinding()]
param(
    [string]$Tag = '',
    [string]$OutputRoot = '',
    [string]$LocalInstaller = '',
    [string]$ReleaseDate = ''
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
if (-not $OutputRoot) {
    $OutputRoot = Join-Path $PSScriptRoot '../packaging/winget'
}
$repo = 'NoramuAIO/Kirlo'
$id = 'NoramuAIO.Kirlo'
$productName = 'Kirlo'
$versionPattern = '(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)'
if ($Tag -and $Tag -cnotmatch "\Av?$versionPattern\z") {
    throw 'Tag must be a stable version in vX.Y.Z format.'
}
if (-not (Get-Command winget -ErrorAction SilentlyContinue)) { throw 'WinGet is required to validate manifests.' }

$cleanupDownload = $false
$download = ''
$version = ''
$url = ''
$releaseDateValue = ''

try {
    if ($LocalInstaller) {
        if (-not (Test-Path -LiteralPath $LocalInstaller)) {
            throw "Local installer not found: $LocalInstaller"
        }
        $file = Get-Item -LiteralPath $LocalInstaller
        $version = if ($Tag) { $Tag.TrimStart('v') } else { $file.VersionInfo.ProductVersion }
        if (-not $version -or $version -cnotmatch "\A$versionPattern\z") {
            throw 'Version must be a stable X.Y.Z version.'
        }
        if ($file.VersionInfo.ProductVersion -ne $version -or $file.VersionInfo.ProductName -ne $productName) {
            throw 'The installer product/version metadata differs from the release tag.'
        }
        $signature = Get-AuthenticodeSignature -LiteralPath $LocalInstaller
        if ($signature.Status -notin @('Valid', 'NotSigned') -or
            $signature.SignerCertificate.Thumbprint -eq '3A93532146A10D3B1FA8DEAF4192AD4A232FFCAC') {
            throw 'The installer has an invalid or test Authenticode signature; publish a production installer first.'
        }
        $sha256 = (Get-FileHash -LiteralPath $LocalInstaller -Algorithm SHA256).Hash.ToUpperInvariant()
        $filename = "Kirlo_${version}_x64-setup.exe"
        $url = "https://github.com/$repo/releases/download/v$version/$filename"
        $releaseDateValue = if ($ReleaseDate) { $ReleaseDate } else { (Get-Date).ToUniversalTime().ToString('yyyy-MM-dd') }
    } else {
        $headers = @{ Accept = 'application/vnd.github+json'; 'User-Agent' = 'Kirlo-WinGet' }
        if ($env:GH_TOKEN) { $headers.Authorization = "Bearer $env:GH_TOKEN" }
        $endpoint = if ($Tag) { "tags/v$($Tag.TrimStart('v'))" } else { 'latest' }
        $release = Invoke-RestMethod "https://api.github.com/repos/$repo/releases/$endpoint" -Headers $headers -TimeoutSec 60
        if ($release.draft -or $release.prerelease -or $release.tag_name -cnotmatch "\Av$versionPattern\z") {
            throw 'Only published stable releases with a vX.Y.Z tag may be submitted.'
        }
        $version = $release.tag_name.Substring(1)
        $filename = "Kirlo_${version}_x64-setup.exe"
        $url = "https://github.com/$repo/releases/download/v$version/$filename"
        $assets = @($release.assets | Where-Object name -CEQ $filename)
        if ($assets.Count -ne 1 -or $assets[0].browser_download_url -cne $url) {
            throw "Release v$version must contain exactly one versioned installer: $filename"
        }

        $download = Join-Path ([IO.Path]::GetTempPath()) "kirlo-winget-$([guid]::NewGuid()).exe"
        $cleanupDownload = $true
        # Use the public, final release asset, after any Authenticode signing.
        Invoke-WebRequest $url -OutFile $download -TimeoutSec 120
        $file = Get-Item -LiteralPath $download
        $sha256 = (Get-FileHash -LiteralPath $download -Algorithm SHA256).Hash.ToUpperInvariant()
        if ($file.Length -ne $assets[0].size) { throw 'The downloaded installer size differs from the release asset.' }
        if ($assets[0].digest -and $assets[0].digest -ine "sha256:$sha256") {
            throw 'The downloaded installer SHA-256 differs from the GitHub release digest.'
        }
        if ($file.VersionInfo.ProductVersion -ne $version -or $file.VersionInfo.ProductName -ne $productName) {
            throw 'The installer product/version metadata differs from the release tag.'
        }
        $signature = Get-AuthenticodeSignature -LiteralPath $download
        if ($signature.Status -notin @('Valid', 'NotSigned') -or
            $signature.SignerCertificate.Thumbprint -eq '3A93532146A10D3B1FA8DEAF4192AD4A232FFCAC') {
            throw 'The installer has an invalid or test Authenticode signature; publish a production installer first.'
        }
        $releaseDateValue = ([DateTimeOffset]$release.published_at).UtcDateTime.ToString('yyyy-MM-dd')
    }

    $resolvedRoot = if ([IO.Path]::IsPathRooted($OutputRoot)) {
        [IO.Path]::GetFullPath($OutputRoot)
    } else {
        [IO.Path]::GetFullPath((Join-Path $PWD.Path $OutputRoot))
    }
    $directory = Join-Path $resolvedRoot "manifests/n/NoramuAIO/Kirlo/$version"
    New-Item -ItemType Directory -Force $directory | Out-Null
    $values = @{
        VERSION = $version
        INSTALLER_URL = $url
        INSTALLER_SHA256 = $sha256
        RELEASE_DATE = $releaseDateValue
    }
    $templates = Join-Path $PSScriptRoot '../packaging/winget/templates'
    $manifestFiles = @(
        "$id.yaml",
        "$id.installer.yaml",
        "$id.locale.en-US.yaml",
        "$id.locale.es-MX.yaml",
        "$id.locale.fr-FR.yaml",
        "$id.locale.tr-TR.yaml"
    )
    foreach ($name in $manifestFiles) {
        $content = Get-Content -LiteralPath (Join-Path $templates $name) -Raw
        foreach ($key in $values.Keys) { $content = $content.Replace("{{$key}}", $values[$key]) }
        if ($content -match '\{\{[A-Z_]+\}\}') { throw "Unresolved placeholder in $name" }
        [IO.File]::WriteAllText((Join-Path $directory $name), $content.Replace("`r`n", "`n"), [Text.UTF8Encoding]::new($false))
    }
    # Native output must not contaminate this script's structured return value.
    & winget validate --manifest $directory --disable-interactivity | Out-Host
    if ($LASTEXITCODE) { throw "WinGet rejected the generated manifest (exit $LASTEXITCODE)." }
    [pscustomobject]@{ Version = $version; Directory = $directory; Sha256 = $sha256; InstallerUrl = $url }
} finally {
    if ($cleanupDownload -and $download) {
        Remove-Item -LiteralPath $download -Force -ErrorAction SilentlyContinue
    }
}
