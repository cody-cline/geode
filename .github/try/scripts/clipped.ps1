# What picture is on the clipboard, by somebody outside.
param([string]$To)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$i = [Windows.Forms.Clipboard]::GetImage()
if (-not $i) { 'no image; text ' + [Windows.Forms.Clipboard]::GetText(); exit }
$b = [Drawing.Bitmap]$i; $c = @{}
foreach ($x in 0..19) { foreach ($y in 0..19) { $c[$b.GetPixel([int]($x * ($b.Width - 1) / 19), [int]($y * ($b.Height - 1) / 19)).ToArgb()] = 1 } }
"image $($b.Width)x$($b.Height), colours $($c.Count)"; $b.Save($To)
