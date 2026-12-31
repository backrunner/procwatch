param(
  [string]$Version = "",
  [string]$InstallDir = "",
  [string]$LibDir = "",
  [string]$Repository = ""
)

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

if ([string]::IsNullOrWhiteSpace($Repository)) {
  $Repository = $env:PROCWATCH_GITHUB_REPOSITORY
}
if ([string]::IsNullOrWhiteSpace($Repository)) {
  $Repository = "backrunner/procwatch"
}

if ([string]::IsNullOrWhiteSpace($Version)) {
  $Version = $env:PROCWATCH_VERSION
}
if ([string]::IsNullOrWhiteSpace($Version)) {
  $Version = $env:PROCWATCH_RELEASE_VERSION
}

if ([string]::IsNullOrWhiteSpace($InstallDir)) {
  $InstallDir = $env:PROCWATCH_INSTALL_DIR
}
if ([string]::IsNullOrWhiteSpace($InstallDir)) {
  $InstallDir = Join-Path $env:LOCALAPPDATA "Programs\Procwatch"
}
if ([string]::IsNullOrWhiteSpace($LibDir)) {
  $LibDir = $env:PROCWATCH_LIB_DIR
}
if ([string]::IsNullOrWhiteSpace($LibDir)) {
  $LibDir = Join-Path $InstallDir "lib\procwatch"
}

if ([string]::IsNullOrWhiteSpace($Version)) {
  try {
    $Latest = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repository/releases/latest"
  } catch {
    if ($_.Exception.Response.StatusCode -eq 404) {
      throw "No stable Procwatch release found. Set PROCWATCH_VERSION to a published version from https://github.com/$Repository/releases."
    }
    throw
  }
  $Version = $Latest.tag_name
}

if ([string]::IsNullOrWhiteSpace($Version)) {
  throw "Could not resolve Procwatch release version. Pass -Version vX.Y.Z or set PROCWATCH_VERSION."
}

$Version = $Version.TrimStart("v")

$ProcessorArch = $env:PROCESSOR_ARCHITECTURE
if ($ProcessorArch -eq "AMD64" -or $ProcessorArch -eq "x86_64") {
  $Target = "x86_64-pc-windows-msvc"
} else {
  throw "Unsupported Windows architecture: $ProcessorArch. Current release artifacts support x86_64 Windows."
}

$ArchiveName = "procwatch-v$Version-$Target.zip"
$ChecksumName = "procwatch-v$Version-checksums.txt"
$BaseUrl = "https://github.com/$Repository/releases/download/v$Version"
$TempRoot = Join-Path ([IO.Path]::GetTempPath()) ("procwatch-install-" + [Guid]::NewGuid().ToString("N"))
$ArchivePath = Join-Path $TempRoot $ArchiveName
$ChecksumPath = Join-Path $TempRoot $ChecksumName
$ExtractDir = Join-Path $TempRoot "extract"

New-Item -ItemType Directory -Path $TempRoot, $ExtractDir -Force | Out-Null

try {
  Write-Host "Installing Procwatch v$Version for $Target"
  Invoke-WebRequest -Uri "$BaseUrl/$ArchiveName" -OutFile $ArchivePath
  Invoke-WebRequest -Uri "$BaseUrl/$ChecksumName" -OutFile $ChecksumPath

  $Expected = $null
  foreach ($Line in Get-Content $ChecksumPath) {
    $Parts = $Line.Trim() -split "\s+"
    if ($Parts -contains $ArchiveName) {
      $Expected = $Parts[0]
      break
    }
  }
  if ([string]::IsNullOrWhiteSpace($Expected)) {
    throw "Checksum for $ArchiveName was not found in $ChecksumName"
  }

  $Actual = (Get-FileHash -Algorithm SHA256 -Path $ArchivePath).Hash.ToLowerInvariant()
  if ($Actual -ne $Expected.ToLowerInvariant()) {
    throw "Checksum mismatch for $ArchiveName"
  }

  Expand-Archive -Force -Path $ArchivePath -DestinationPath $ExtractDir

  $Candidates = @(
    (Join-Path $ExtractDir "procwatch-v$Version-$Target\procwatch.exe"),
    (Join-Path $ExtractDir "bin\procwatch.exe"),
    (Join-Path $ExtractDir "procwatch.exe")
  )
  $Binary = $Candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
  if ([string]::IsNullOrWhiteSpace($Binary)) {
    throw "Procwatch binary was not found in $ArchiveName"
  }

  New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
  $Destination = Join-Path $InstallDir "procwatch.exe"
  Copy-Item -Force $Binary $Destination

  $AssetCandidates = @(
    (Join-Path $ExtractDir "procwatch-v$Version-$Target\lib\procwatch"),
    (Join-Path $ExtractDir "lib\procwatch")
  )
  $AssetRoot = $AssetCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
  if (-not [string]::IsNullOrWhiteSpace($AssetRoot)) {
    New-Item -ItemType Directory -Path $LibDir -Force | Out-Null
    Remove-Item -Recurse -Force (Join-Path $LibDir "node-support") -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force (Join-Path $LibDir "cluster-shim") -ErrorAction SilentlyContinue
    Copy-Item -Recurse -Force (Join-Path $AssetRoot "*") $LibDir
    Write-Host "Installed Procwatch runtime assets to $LibDir"
  } else {
    Write-Warning "Runtime assets were not found in $ArchiveName; JavaScript config loading and cluster mode may require PROCWATCH_NODE_SUPPORT_LOADER and PROCWATCH_CLUSTER_SHIM."
  }

  if ($env:PROCWATCH_SKIP_PATH -ne "1") {
    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $PathParts = @()
    if (-not [string]::IsNullOrWhiteSpace($UserPath)) {
      $PathParts = @($UserPath.Split(";") | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    }
    if ($PathParts -notcontains $InstallDir) {
      $NewUserPath = (($PathParts + $InstallDir) -join ";")
      [Environment]::SetEnvironmentVariable("Path", $NewUserPath, "User")
      $env:Path = "$InstallDir;$env:Path"
      Write-Host "Added $InstallDir to the user PATH. Open a new terminal if procwatch is not found."
    }
  }

  Write-Host "Installed Procwatch to $Destination"
  Write-Host "Try: procwatch --version"
} finally {
  Remove-Item -Recurse -Force $TempRoot -ErrorAction SilentlyContinue
}
