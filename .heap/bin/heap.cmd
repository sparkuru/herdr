@echo off
setlocal DisableDelayedExpansion
set "NoDefaultCurrentDirectoryInExePath=1"
py.exe -3 -IS -c "import sys; sys.exit(sys.version_info < (3, 9))" >nul 2>&1
if errorlevel 1 goto python
py.exe -3 -IS "%~dp0..\scripts\heap.py" %*
exit /b %errorlevel%
:python
python.exe -IS -c "import sys; sys.exit(sys.version_info < (3, 9))" >nul 2>&1
if errorlevel 1 goto missing
python.exe -IS "%~dp0..\scripts\heap.py" %*
exit /b %errorlevel%
:missing
echo Heap requires Python 3.9+. Install Python and add py.exe or python.exe to PATH, then retry. 1>&2
exit /b 127
