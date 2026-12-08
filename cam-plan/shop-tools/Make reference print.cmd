@echo off
rem Double-click: pick a part's STEP model and Millmold makes a reference print (PDF) beside it.
rem It never writes over a file that is there already. The work is in the .ps1 of the same name.
powershell.exe -NoProfile -ExecutionPolicy Bypass -STA -File "%~dp0Make reference print.ps1" %*
if errorlevel 1 pause
