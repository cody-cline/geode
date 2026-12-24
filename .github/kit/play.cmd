@echo off
rem Minecraft in the sandbox, in a server on this computer, until you close it. Writes play.txt.
echo The game opens by itself in two or three minutes. Close it when you are done.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0kit.ps1" play
