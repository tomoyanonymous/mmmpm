# Installs mmmpm and mimium on Windows:
#
#   powershell -ExecutionPolicy Bypass -c "irm https://github.com/tomoyanonymous/mmmpm/releases/latest/download/install.ps1 | iex"
#
# mmmpm-installer.ps1, which this runs, documents further options.

$ErrorActionPreference = 'Stop'

$base = if ($env:MMMPM_INSTALLER_URL) { $env:MMMPM_INSTALLER_URL } else { 'https://github.com/tomoyanonymous/mmmpm/releases/latest/download' }

# In a process of its own, because the script can end the process.
powershell -NoProfile -ExecutionPolicy Bypass -Command "`$ErrorActionPreference = 'Stop'; irm '$base/mmmpm-installer.ps1' | iex"
if ($LASTEXITCODE -ne 0) { throw 'Failed to install mmmpm' }

# The same order as in mmmpm-installer.ps1
$bin = @($env:MMMPM_INSTALL_DIR, $env:CARGO_DIST_FORCE_INSTALL_DIR, $env:MMMPM_UNMANAGED_INSTALL, $env:XDG_BIN_HOME, (Join-Path $HOME '.local\bin')) | Where-Object { $_ } | Select-Object -First 1
$mmmpm = Join-Path $bin 'mmmpm.exe'
& $mmmpm mimium install
if ($LASTEXITCODE -ne 0) { throw "mmmpm is installed, but mimium is not. To try again, run: $mmmpm mimium install" }
