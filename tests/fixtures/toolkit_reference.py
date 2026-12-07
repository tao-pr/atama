import re
VALS=[(1000,"M"),(900,"CM"),(500,"D"),(400,"CD"),(100,"C"),(90,"XC"),(50,"L"),(40,"XL"),(10,"X"),(9,"IX"),(5,"V"),(4,"IV"),(1,"I")]
def to_roman(n):
    if not isinstance(n,int) or not 1<=n<=3999: raise ValueError(n)
    out=""
    for v,s in VALS:
        while n>=v: out+=s; n-=v
    return out
def from_roman(s):
    if not s or not re.fullmatch(r"[MDCLXVI]+",s): raise ValueError(s)
    total=0;i=0
    for v,sym in VALS:
        while s.startswith(sym,i): total+=v;i+=len(sym)
    if i!=len(s) or total>3999 or to_roman(total)!=s: raise ValueError(s)
    return total
def slugify(t): return re.sub(r"[^a-z0-9]+","-",t.lower()).strip("-")
def parse_duration(t):
    m=re.fullmatch(r"(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s)?",t)
    if not t or not m: raise ValueError(t)
    h,mi,s=(int(x or 0) for x in m.groups()); return h*3600+mi*60+s
def wrap(text,width):
    lines=[];cur=""
    for w in text.split():
        while len(w)>width:
            if cur: lines.append(cur);cur=""
            lines.append(w[:width]);w=w[width:]
        if not w: continue
        if not cur: cur=w
        elif len(cur)+1+len(w)<=width: cur+=" "+w
        else: lines.append(cur);cur=w
    if cur: lines.append(cur)
    return lines
