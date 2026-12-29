& {
    $ErrorActionPreference = 'Stop'
    $repo = 'TimmyMC/PlanBan'
    $url = $env:CLABBY_RELEASE_URL
    if (!$url) { $url = "https://github.com/$repo/releases/latest/download" }
    $bin = $env:CLABBY_INSTALL_DIR
    if (!$bin) { $bin = Join-Path $env:LOCALAPPDATA 'Clabby\bin' }
    $tmp = Join-Path $bin ([guid]::NewGuid().ToString())
    New-Item -ItemType Directory -Path $tmp -Force | Out-Null
    try {
        $asset = 'clabby-windows-x64.exe'
        $file = Join-Path $tmp $asset
        $manifest = Join-Path $tmp 'release.json'
        Invoke-WebRequest "$url/release.json" -UseBasicParsing -OutFile $manifest
        Invoke-WebRequest "$url/$asset" -UseBasicParsing -OutFile $file
        if (Get-Command gh -ErrorAction SilentlyContinue) {
            $loggedIn = & {
                $ErrorActionPreference = 'Continue'
                gh auth status --hostname github.com *> $null
                $LASTEXITCODE -eq 0
            }
            if ($loggedIn) {
                $bundle = Join-Path $tmp 'provenance.jsonl'
                Invoke-WebRequest "$url/provenance.jsonl" -UseBasicParsing -OutFile $bundle
                foreach ($path in $manifest, $file) {
                    gh attestation verify $path --bundle $bundle --repo $repo `
                        --signer-workflow "$repo/.github/workflows/build-release.yml" `
                        --source-ref refs/heads/trunk --deny-self-hosted-runners
                    if ($LASTEXITCODE) { throw 'Invalid build attestation' }
                }
            }
        }
        $expected = (Get-Content -Raw $manifest | ConvertFrom-Json).sha256.$asset
        $sha = [Security.Cryptography.SHA256]::Create()
        try { $hash = [BitConverter]::ToString($sha.ComputeHash([IO.File]::ReadAllBytes($file))) }
        finally { $sha.Dispose() }
        if ($hash.Replace('-', '') -ne $expected) { throw 'Checksum mismatch' }
        $dest = Join-Path $bin 'clabby.exe'
        if (Test-Path -LiteralPath $dest) { [IO.File]::Replace($file, $dest, "$tmp\previous") }
        else { [IO.File]::Move($file, $dest) }
        if (!$env:CLABBY_INSTALL_DIR) {
            $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
            if ($bin -notin ($userPath -split ';')) {
                [Environment]::SetEnvironmentVariable('Path', "$bin;$userPath", 'User')
            }
            if ($bin -notin ($env:Path -split ';')) { $env:Path = "$bin;$env:Path" }
        }
        Write-Output "Installed $dest"
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force
    }
}
