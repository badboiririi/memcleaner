param([Parameter(Mandatory)][guid]$DatabaseId)

$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $subscriptions = @(cf accounts subscriptions get --per-page 50 2>&1 | ForEach-Object { $_.ToString().Trim() })
    if ($LASTEXITCODE -ne 0 -or $subscriptions -notcontains '[]' -or ($subscriptions -join ' ') -notmatch '"next_page":false') {
        throw 'Cloudflare Free could not be confirmed. Deployment stopped.'
    }

    $metadata = cargo +stable-x86_64-pc-windows-msvc metadata --no-deps --locked --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Could not read the Cargo package.' }
    $version = ($metadata.packages | Where-Object name -eq 'memfree').version
    if ($version -notmatch '^(0|[1-9][0-9]{0,4})(\.(0|[1-9][0-9]{0,4})){2}$' -or
        ($version -split '\.' | Where-Object { [int]$_ -gt 65535 })) {
        throw 'The version must be a stable major.minor.patch version with each part at most 65535.'
    }

    cargo +stable-x86_64-pc-windows-msvc build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
    $exe = Get-Item (Join-Path $metadata.target_directory 'release/memfree.exe')
    if ($exe.Length -lt 1 -or $exe.Length -gt 25MB) { throw 'EXE exceeds the Workers static asset size limit.' }

    $stage = Join-Path $metadata.target_directory 'cloudflare-release'
    $output = Join-Path $stage '.cloudflare/output/v1'
    $worker = Join-Path $output 'workers/default'
    $bundle = Join-Path $worker 'bundle'
    $assets = Join-Path $worker 'assets'
    $downloads = Join-Path $assets 'downloads'
    New-Item -ItemType Directory -Path $bundle,$downloads -Force | Out-Null
    $filename = "MemCleaner-v$version-windows-x64.exe"
    $artifact = Join-Path $downloads $filename
    Copy-Item -LiteralPath $exe.FullName -Destination $artifact -Force
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'worker.js') -Destination $bundle -Force
    $sha256 = (Get-FileHash -LiteralPath $artifact -Algorithm SHA256).Hash.ToLowerInvariant()
    $size = $exe.Length.ToString([Globalization.CultureInfo]::InvariantCulture)
    $signed = [string]::Join([string][char]10, [string[]]@('MemCleaner update v1', $version, $size, $sha256, ''))
    $key = [System.Security.Cryptography.CngKey]::Open('MemCleaner.UpdateSigning.v1')
    try {
        $expectedKey = [System.IO.File]::ReadAllBytes((Join-Path $PSScriptRoot 'update-signing-public.cng'))
        $publicKey = $key.Export([System.Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
        if ([Convert]::ToBase64String($publicKey) -cne [Convert]::ToBase64String($expectedKey)) {
            throw 'The signing key does not match the public key built into MemCleaner.'
        }
        $signer = [System.Security.Cryptography.ECDsaCng]::new($key)
        try {
            $signature = $signer.SignData([Text.Encoding]::UTF8.GetBytes($signed),
                [System.Security.Cryptography.HashAlgorithmName]::SHA256,
                [System.Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation)
        } finally {
            $signer.Dispose()
        }
    } finally {
        $key.Dispose()
    }
    @{
        version = $version
        size = $exe.Length
        sha256 = $sha256
        signature = [Convert]::ToHexString($signature).ToLowerInvariant()
    } | ConvertTo-Json -Compress | Set-Content -LiteralPath (Join-Path $assets 'latest.json') -Encoding ascii
    "/latest.json`n  Cache-Control: no-cache`n/downloads/*`n  Content-Disposition: attachment" |
        Set-Content -LiteralPath (Join-Path $assets '_headers') -Encoding ascii
    '{"buildContext":{"isPreview":false}}' | Set-Content -LiteralPath (Join-Path $output 'config.json') -Encoding ascii
    @{
        name = 'memcleaner'
        compatibilityDate = '2025-11-01'
        workersDev = $true
        previewUrls = $false
        observability = @{ enabled = $false }
        assets = @{ htmlHandling = 'none'; runWorkerFirst = @('/api/install') }
        env = @{ INSTALLS = @{ type = 'd1'; id = $DatabaseId.ToString() } }
        manifest = @{ type = 'complete'; mainModule = 'worker.js'; modules = @{ 'worker.js' = @{ type = 'esm' } } }
    } | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $worker 'worker.config.json') -Encoding ascii

    Push-Location $stage
    try {
        cf deploy --prebuilt --provision=false --tag "v$version"
        if ($LASTEXITCODE -ne 0) { throw 'Cloudflare deployment failed.' }
    } finally {
        Pop-Location
    }
    Write-Output $artifact
} finally {
    Pop-Location
}
