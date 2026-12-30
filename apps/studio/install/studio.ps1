# Installs Telo Studio for the current user on Windows, and opens it:
#
#   irm https://telo.sh/studio.ps1 | iex
#
# It downloads this release's installer, holds it to checksums.txt of the same release and runs it silently: Studio
# is installed for the current user, with its shortcuts and its entry in Installed apps. Run again, it downloads only
# a newer release, then opens Studio. It takes no arguments and needs no administrator.
#
# The release renders the version and the address of its files in below; a copy that still holds a placeholder is a
# template.

function Install-TeloStudio {
    param([string[]]$Given)

    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $version = '@TELO_STUDIO_VERSION@'
    $releaseUrl = '@TELO_STUDIO_RELEASE_URL@'
    $name = 'telo-studio'
    $server = 'irm https://telo.sh/studio-server.ps1 | iex'

    function Stop-Install([string]$Message) {
        [Console]::Error.WriteLine("studio.ps1: $Message")
        $global:LASTEXITCODE = 1
    }

    if ($version.StartsWith('@') -or $releaseUrl.StartsWith('@')) {
        Stop-Install 'this copy is a template; run the one at https://telo.sh/studio.ps1'
        return
    }
    if ($Given) {
        Stop-Install "Telo Studio takes no arguments, and '$($Given[0])' was given. The Studio server takes them: & ([scriptblock]::Create((irm https://telo.sh/studio-server.ps1))) $Given"
        return
    }

    # The machine's value: a process's own names what it was built for, and RuntimeInformation can answer null.
    $arch = ([string][Environment]::GetEnvironmentVariable('PROCESSOR_ARCHITECTURE', 'Machine')).ToLowerInvariant()
    if ($arch -ne 'amd64') {
        Stop-Install "no Telo Studio for windows-$arch. Builds exist for macOS on arm64 and amd64, Linux (glibc) on amd64 and Windows on amd64. To use Studio in a browser instead, run the Studio server: $server"
        return
    }

    # What the installer records of the current user's install: its version and its directory, quoted.
    $find = {
        $entry = Get-ItemProperty -LiteralPath "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$name" -ErrorAction SilentlyContinue
        if ($entry -and $entry.InstallLocation) {
            $program = Join-Path $entry.InstallLocation.Trim('"') "$name.exe"
            if (Test-Path -LiteralPath $program) { @{ Version = [string]$entry.DisplayVersion; Program = $program } }
        }
    }
    # Whether the installed version is no older than this release's, by their numeric parts.
    $core = { param($text) [version]($text -replace '[-+].*$', '') }
    $installed = & $find
    $isCurrent = $false
    if ($installed -and $installed.Version) {
        $isCurrent = ($installed.Version -eq $version) -or ((& $core $installed.Version) -gt (& $core $version))
    }

    if (-not $isCurrent) {
        # A silent installer ends a running Studio, and what it had unsaved with it.
        if ($installed -and (Get-Process -Name $name -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $installed.Program })) {
            Stop-Install "Telo Studio $($installed.Version) is running; quit it and run this again to install $version. Nothing was installed."
            return
        }
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $asset = "${name}_${version}_x64-setup.exe"
        $work = Join-Path ([IO.Path]::GetTempPath()) ("$name." + [guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $work | Out-Null
        try {
            Write-Host -NoNewline "Downloading Telo Studio $version (windows-$arch)... "
            try {
                Invoke-WebRequest -UseBasicParsing -Uri "$releaseUrl/checksums.txt" -OutFile (Join-Path $work 'checksums.txt')
                Invoke-WebRequest -UseBasicParsing -Uri "$releaseUrl/$asset" -OutFile (Join-Path $work $asset)
            } catch {
                Write-Host ''
                Stop-Install "$releaseUrl could not be downloaded ($($_.Exception.Message)); nothing was installed."
                return
            }
            $expected = $null
            foreach ($line in Get-Content -LiteralPath (Join-Path $work 'checksums.txt')) {
                $fields = $line -split '\s+', 2
                if ($fields.Count -eq 2 -and $fields[1].Trim() -eq $asset) { $expected = $fields[0].ToLowerInvariant() }
            }
            if (-not $expected) {
                Write-Host ''
                Stop-Install "checksums.txt lists no $asset; nothing was installed."
                return
            }
            $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $work $asset)).Hash.ToLowerInvariant()
            if ($actual -ne $expected) {
                Write-Host ''
                Stop-Install "$asset does not match checksums.txt; nothing was installed."
                return
            }
            Write-Host 'verified against checksums.txt'
            $setup = Start-Process -FilePath (Join-Path $work $asset) -ArgumentList '/S' -Wait -PassThru
            if ($setup.ExitCode -ne 0) {
                Stop-Install "$asset ended with exit code $($setup.ExitCode); Telo Studio $version was not installed."
                return
            }
        } finally {
            Remove-Item -Recurse -Force -LiteralPath $work -ErrorAction SilentlyContinue
        }
        $installed = & $find
        if (-not $installed) {
            Stop-Install "$asset ended without an error, but no installed Telo Studio is recorded for this user."
            return
        }
        Write-Host "Installed in $(Split-Path -Parent $installed.Program)"
    }

    Start-Process -FilePath $installed.Program
    Write-Host 'Telo Studio is open. Next time, open it from the Start menu.'
}

Install-TeloStudio -Given $args
