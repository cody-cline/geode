import json,os,socket,struct,sys,threading,time
at=os.path.join(os.environ.get('XDG_RUNTIME_DIR') or os.environ['TMPDIR'],'discord-ipc-0'); os.path.exists(at) and os.remove(at); out=open(sys.argv[1],'a',buffering=1)
s=socket.socket(socket.AF_UNIX); s.bind(at); s.listen(8)
def one(c,n):
    def get(k):
        b=b''
        while len(b)<k:
            m=c.recv(k-len(b))
            if not m: raise EOFError
            b+=m
        return b
    def put(op,d): b=json.dumps(d).encode(); c.sendall(struct.pack('<II',op,len(b))+b)
    try:
        while True:
            op,ln=struct.unpack('<II',get(8)); t=get(ln).decode(); out.write(f'{time.strftime("%X")} #{n} op {op} {t}\n')
            d=json.loads(t) if t else {}
            if op==0: put(1,{"cmd":"DISPATCH","data":{"v":1,"config":{"cdn_host":"cdn.discordapp.com","api_endpoint":"//discord.com/api","environment":"production"},"user":{"id":"53908232506183680","username":"made.up","discriminator":"0","global_name":"Made Up","avatar":None,"bot":False,"flags":0,"premium_type":0}},"evt":"READY","nonce":None})
            elif op==1: put(1,{"cmd":d.get("cmd"),"data":(d.get("args") or {}).get("activity") or {},"evt":None,"nonce":d.get("nonce")})
            elif op==3: put(4,d)
    except (EOFError,OSError) as e: out.write(f'{time.strftime("%X")} #{n} over {e!r}\n')
n=0
while True:
    c,_=s.accept(); n+=1; threading.Thread(target=one,args=(c,n),daemon=True).start()
