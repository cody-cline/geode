"""pack.py <artifact folder> <steps.txt with places to fill> <minutes> <lan minutes> <out folder>: the laptop kit, one zip and its steps."""
import hashlib, os, re, sys, zipfile
kit, steps, minutes, lan, out = sys.argv[1:]
want = {'geode-test.exe', 'geode-window.exe', 'geode-window.exe.manifest', 'sandbox-test.exe', 'kit.ps1', 'test.cmd', 'play.cmd', 'steps.txt'} | {
    'scripts/' + n for n in ('drag.jar', 'files.txt', 'geodetest.jar', 'heard.ps1', 'lan.txt', 'newest.txt', 'old.txt', 'peek.jar', 'picktest.jar', 'play.txt', 'speed.txt', 'voice.txt')}
have = {os.path.relpath(os.path.join(at, f), kit).replace(os.sep, '/') for at, _, fs in os.walk(kit) for f in fs}
assert have == want, (have - want, want - have)
text = open(steps).read()
fill = {'@MINUTES@': minutes, '@LAN@': lan, '@COMMIT@': 'cb18190b5c438b2db6382e2af6f297dbef2a2a98'}
for a, b in fill.items():
    assert text.count(a) == 1, a
    text = text.replace(a, b)
os.makedirs(out)
zip_ = os.path.join(out, 'geode-voice-windows-portable.zip')
with zipfile.ZipFile(zip_, 'w', zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for name in sorted(have):
        data = open(os.path.join(kit, name), 'rb').read()
        if name == 'steps.txt':
            data = text.replace('@SIZE@ bytes', 'in the steps.txt that lies beside this zip').replace('@HASH@', 'in the same place').encode()
        z.writestr(name, data)
size, sha = os.path.getsize(zip_), hashlib.sha256(open(zip_, 'rb').read()).hexdigest()
text = text.replace('@SIZE@', str(size)).replace('@HASH@', sha)
assert not re.search('@[A-Z]+@', text)
open(os.path.join(out, 'steps.txt'), 'w').write(text)
print(size, sha)
