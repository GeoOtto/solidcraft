# Make a reference print of a part that has no print: pick its STEP model, and Millmold's
# `reference-print` command makes a one-sheet PDF beside it (views, overall sizes, hole sizes and
# a hole table, the shop title block marked REFERENCE ONLY). It never writes over a file: when the
# name is taken it adds (2), (3) and so on. The PDF opens when it is made.
#
# It finds Millmold from the "Millmold Preview" desktop shortcut, else the newest build under
# K:\Millmold\Preview\builds. A logo PNG named mmt-logo.png beside this script goes in the
# title block. Nothing is read or written anywhere else.
param([string]$Step)

Add-Type -AssemblyName System.Windows.Forms
$ErrorActionPreference = 'Stop'

function Say([string]$text, [string]$icon = 'Information') {
    [void][System.Windows.Forms.MessageBox]::Show($text, 'Make reference print', 'OK', $icon)
}

function Find-Millmold {
    $shell = New-Object -ComObject WScript.Shell
    foreach ($desk in @([Environment]::GetFolderPath('Desktop'), [Environment]::GetFolderPath('CommonDesktopDirectory'))) {
        foreach ($link in Get-ChildItem -LiteralPath $desk -Filter 'Millmold Preview*.lnk' -ErrorAction SilentlyContinue) {
            $target = $shell.CreateShortcut($link.FullName).TargetPath
            if ($target -and $target.EndsWith('.exe') -and (Test-Path -LiteralPath $target)) { return $target }
        }
    }
    $builds = Join-Path $PSScriptRoot 'Preview\builds'
    if (Test-Path -LiteralPath $builds) {
        foreach ($build in Get-ChildItem -LiteralPath $builds -Directory | Sort-Object Name -Descending) {
            foreach ($name in @('solidcraft.exe', 'millmold.exe')) {
                $exe = Get-ChildItem -LiteralPath $build.FullName -Filter $name -Recurse -ErrorAction SilentlyContinue | Select-Object -First 1
                if ($exe) { return $exe.FullName }
            }
        }
    }
    return $null
}

try {
    if (-not $Step) {
        $pick = New-Object System.Windows.Forms.OpenFileDialog
        $pick.Title = 'Pick the part''s 3D model (STEP) to make a reference print of'
        $pick.Filter = 'STEP model (*.step;*.stp)|*.step;*.stp'
        if (Test-Path -LiteralPath 'K:\Current Projects') { $pick.InitialDirectory = 'K:\Current Projects' }
        if ($pick.ShowDialog() -ne 'OK') { exit 0 }
        $Step = $pick.FileName
    }
    $exe = Find-Millmold
    if (-not $exe) {
        Say "Millmold Preview isn't installed on this PC. Run ""Install or Update Millmold Preview"" in K:\Millmold first." 'Warning'
        exit 1
    }

    # The shop's model names read <part>_3D_Model_Rev_<rev>; any other name is used whole as the part number.
    $stem = [IO.Path]::GetFileNameWithoutExtension($Step)
    $part = $stem; $rev = $null
    if ($stem -match '^(?<part>.+?)_3D_Model(_Rev_(?<rev>[^_]+))?') { $part = $Matches.part; $rev = $Matches.rev }
    $name = if ($rev) { "${part}_Rev_${rev}_Reference_Print" } else { "${part}_Reference_Print" }
    $folder = Split-Path -LiteralPath $Step -Parent
    $out = Join-Path $folder "$name.pdf"
    for ($n = 2; Test-Path -LiteralPath $out; $n++) { $out = Join-Path $folder "$name ($n).pdf" }

    $arguments = @('--cli', 'reference-print', $Step, '--out', $out, '--part', $part, '--date', (Get-Date -Format 'MM/dd/yyyy'))
    if ($rev) { $arguments += @('--rev', $rev) }
    $logo = Join-Path $PSScriptRoot 'mmt-logo.png'
    if (Test-Path -LiteralPath $logo) { $arguments += @('--logo', $logo) }

    $errors = [IO.Path]::GetTempFileName()
    $quoted = $arguments | ForEach-Object { '"' + ($_ -replace '"', '\"') + '"' }
    $run = Start-Process -FilePath $exe -ArgumentList $quoted -Wait -PassThru -WindowStyle Hidden -RedirectStandardError $errors -RedirectStandardOutput ([IO.Path]::GetTempFileName())
    $said = (Get-Content -LiteralPath $errors -Raw -ErrorAction SilentlyContinue)
    Remove-Item -LiteralPath $errors -ErrorAction SilentlyContinue
    if ($run.ExitCode -ne 0 -or -not (Test-Path -LiteralPath $out)) {
        if (-not $said) { $said = "Millmold stopped (code $($run.ExitCode)) without saying why." }
        Say "No print was made for $stem.`n`n$($said.Trim())" 'Warning'
        exit 1
    }
    Start-Process -FilePath $out
} catch {
    Say "No print was made: $($_.Exception.Message)" 'Error'
    exit 1
}
