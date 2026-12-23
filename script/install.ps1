# Installs the latest release of Janus for this user, on Windows (x64):
#
#   irm https://raw.githubusercontent.com/1in0511/janus-ai/main/script/install.ps1 | iex
#
# The program goes to %LOCALAPPDATA%\Programs\Janus, with an entry in the Start menu. It
# needs no administrator. Set $env:JANUS_VERSION = "1.1.0" first for another version.
& {
    $ErrorActionPreference = "Stop"
    $ProgressPreference = "SilentlyContinue"
    $releases = if ($env:JANUS_RELEASES) { $env:JANUS_RELEASES } else { "https://github.com/1in0511/janus-ai/releases" }
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $version = $env:JANUS_VERSION
    if (-not $version) {
        # The page of the latest release is found under its tag.
        $answer = Invoke-WebRequest -UseBasicParsing -Uri "$releases/latest"
        $address = if ($answer.BaseResponse.ResponseUri) { $answer.BaseResponse.ResponseUri } else { $answer.BaseResponse.RequestMessage.RequestUri }
        $version = $address.Segments[-1]
    }
    $version = $version.TrimStart("v")
    if ($version -notmatch '^\d+\.\d+') { throw "No release was found at $releases/latest." }

    $name = "Janus-$version-windows-x86_64"
    $work = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
    New-Item -ItemType Directory -Path $work | Out-Null
    try {
        Write-Host "Downloading $name.zip"
        $zip = Join-Path $work "$name.zip"
        try { Invoke-WebRequest -UseBasicParsing -Uri "$releases/download/v$version/$name.zip" -OutFile $zip }
        catch { throw "Version $version has no $name.zip. All downloads: $releases" }

        # The download is whole when it is what SHA256SUMS of the release says.
        $sums = Join-Path $work "SHA256SUMS"
        Invoke-WebRequest -UseBasicParsing -Uri "$releases/download/v$version/SHA256SUMS" -OutFile $sums
        $line = Get-Content $sums | Where-Object { ($_ -split '\s+\*?')[1] -eq "$name.zip" } | Select-Object -First 1
        if (-not $line -or ($line -split '\s+')[0] -ne (Get-FileHash -Algorithm SHA256 $zip).Hash) {
            throw "$name.zip is not what the release says it should be. Nothing was installed."
        }

        Expand-Archive -Path $zip -DestinationPath $work
        $folder = Join-Path $env:LOCALAPPDATA "Programs\Janus"
        # A running program cannot be replaced.
        $running = Get-Process janus -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$folder\*" }
        if ($running) { throw "Janus is running. Close it and run this again." }
        # Copied beside the old version first: a copy that fails leaves that as it is.
        $new = "$folder.new"
        if (Test-Path $new) { Remove-Item -Recurse -Force $new }
        New-Item -ItemType Directory -Force -Path (Split-Path $folder) | Out-Null
        Copy-Item -Recurse (Join-Path $work $name) $new
        if (Test-Path $folder) { Remove-Item -Recurse -Force $folder }
        Move-Item $new $folder

        $shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut(
            (Join-Path ([Environment]::GetFolderPath("Programs")) "Janus.lnk"))
        $shortcut.TargetPath = Join-Path $folder "janus.exe"
        $shortcut.WorkingDirectory = [Environment]::GetFolderPath("UserProfile")
        $shortcut.Save()
        Write-Host "Janus $version is in the Start menu, and here: $folder"
    } finally {
        Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
    }
}
