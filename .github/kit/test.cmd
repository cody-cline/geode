@echo off
rem All of it by itself, with nobody there. Writes result.txt.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0kit.ps1" test
