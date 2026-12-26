# Run only the offscreen Rust test. Keep the caller's environment and cwd intact.
[CmdletBinding()]
param(
    [string[]] $Scene = @('all'),
    [ValidateSet('Capture', 'Check', 'Update')]
    [string] $Mode = 'Capture',
    [ValidatePattern('^\d+x\d+$')]
    [string] $Size = '1180x760',
    [double] $Scale = 1,
    [string] $Language = 'zh',
    [string] $Theme = 'Hazelnut',
    [switch] $LivePerformance
)

$ErrorActionPreference = 'Stop'
if ($LivePerformance) {
    if ($Mode -ne 'Capture') { throw 'Live readings are not suitable for image baselines.' }
    if ($Scene -contains 'all') { $Scene = @('performance-live') }
    elseif ($Scene -notcontains 'performance-live') { $Scene += 'performance-live' }
}
$start = [System.Diagnostics.ProcessStartInfo]::new()
$start.FileName = 'cargo'
$start.WorkingDirectory = Split-Path -Parent $PSScriptRoot
$start.Arguments = 'test --locked --profile visual --features visual-tests --bin squirreldisk -- visual::screens --ignored --exact --nocapture'
$start.UseShellExecute = $false
$start.CreateNoWindow = $true
$start.RedirectStandardOutput = $true
$start.RedirectStandardError = $true
$start.StandardOutputEncoding = [Text.Encoding]::UTF8
$start.EnvironmentVariables['OSMCP_VISUAL_SCENE'] = $Scene -join ','
$start.EnvironmentVariables['OSMCP_VISUAL_MODE'] = $Mode.ToLowerInvariant()
$start.EnvironmentVariables['OSMCP_VISUAL_SIZE'] = $Size
$start.EnvironmentVariables['OSMCP_VISUAL_SCALE'] = $Scale.ToString([Globalization.CultureInfo]::InvariantCulture)
$start.EnvironmentVariables['OSMCP_VISUAL_LANGUAGE'] = $Language
$start.EnvironmentVariables['OSMCP_VISUAL_THEME'] = $Theme
$start.EnvironmentVariables['UPDATE_SNAPSHOTS'] = if ($Mode -eq 'Update') { 'force' } else { '0' }
$process = [System.Diagnostics.Process]::Start($start)
try {
    # Drain Cargo's build progress even while waiting for the first test output.
    $errors = $process.StandardError.BaseStream.CopyToAsync([Console]::OpenStandardError())
    $ran = $false
    while ($null -ne ($line = $process.StandardOutput.ReadLine())) {
        Write-Output $line
        if ($line -match '^test result: ok\. 1 passed;') { $ran = $true }
    }
    $process.WaitForExit()
    $null = $errors.GetAwaiter().GetResult()
    if ($process.ExitCode -ne 0) { throw "Visual tests failed (cargo exit $($process.ExitCode))" }
    if (-not $ran) { throw 'Cargo did not run visual::screens' }
} finally {
    $process.Dispose()
}
