& {
    $ErrorActionPreference = 'Stop'
    if (($env:PROCESSOR_ARCHITEW6432, $env:PROCESSOR_ARCHITECTURE) -notcontains 'AMD64') {
        throw 'nxa requires Windows x64.'
    }
    $asset = 'nxa-windows-x64.exe'
    $url = "https://github.com/immane/nxa/releases/latest/download/$asset"
    try {
        $checksum = (Invoke-WebRequest -UseBasicParsing "$url.sha256").Content
    } catch {
        if ([int]$_.Exception.Response.StatusCode -ne 404) { throw }
        $releases = Invoke-RestMethod 'https://api.github.com/repos/immane/nxa/releases'
        $release = $releases | Where-Object {
            $_.tag_name -match '^v[0-9A-Za-z.-]+$' -and $_.assets.name -contains $asset
        } | Select-Object -First 1
        if (!$release) { throw 'No nxa terminal package published yet.' }
        $url = "https://github.com/immane/nxa/releases/download/$($release.tag_name)/$asset"
        $checksum = (Invoke-WebRequest -UseBasicParsing "$url.sha256").Content
    }
    if ($checksum -is [byte[]]) { $checksum = [Text.Encoding]::ASCII.GetString($checksum) }
    $bin = Join-Path $env:LOCALAPPDATA 'Programs\nxa\bin'
    $null = New-Item -ItemType Directory -Force -Path $bin
    $target = Join-Path $bin 'nxa.exe'
    $marker = Join-Path $bin '.nxa-managed'
    if ((Test-Path -LiteralPath $target) -and !(Test-Path -LiteralPath $marker -PathType Leaf)) {
        throw "Existing installation at $target; move it first."
    }
    $tmp = Join-Path $bin "$([guid]::NewGuid()).exe"
    try {
        Write-Host "Downloading $url"
        Invoke-WebRequest -UseBasicParsing $url -OutFile $tmp
        $digest = (Get-FileHash $tmp -Algorithm SHA256).Hash
        if ($checksum.Trim() -ne "$digest  $asset") { throw 'nxa checksum verification failed.' }
        Unblock-File -LiteralPath $tmp -ErrorAction SilentlyContinue
        & $tmp --version
        if ($LASTEXITCODE -ne 0) { throw 'nxa startup check failed.' }
        $null = New-Item -ItemType File -Force -Path $marker
        Move-Item -LiteralPath $tmp -Destination $target -Force
    } finally {
        if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp }
    }
    $path = [Environment]::GetEnvironmentVariable('Path', 'User')
    if ($path -split ';' -notcontains $bin) {
        [Environment]::SetEnvironmentVariable('Path', "$bin;$path".TrimEnd(';'), 'User')
    }
    if ($env:Path -split ';' -notcontains $bin) { $env:Path = "$bin;$env:Path" }
    Write-Host 'Ready! Run nxa in your project.'
}
