"""Draws the terrain of the Journey page (ui/journey/map.svg).

Run once, from the repository root:  python tools/gen_journey_map.py
The drawing is deterministic (fixed random seeds). Ink is `--text`, paper is `--surf`
(= the page background), so the page theme colours it; everything that depends on the person's
data (travelled route, waypoint marks, current marker, yearly pennants) is added by ui/journey.js.

Waypoint ladder: 22 waypoints (1 ... 10000 citations). Their places on the route are written as
fractions of its length into data-wp of #jr-route. A total above 10000 is shown as "10000+" at the
last waypoint for now.
"""
import math, random, sys, re, os
random.seed(11)
W,H=3200,2000
OUT=os.path.join(os.path.dirname(os.path.abspath(__file__)),"..","ui","journey","map.svg")
S3=0.866
def f(v): return f"{v:.1f}"
def jit(v,a=1.0): return v+random.uniform(-a,a)

# ---------------- spline helpers
def cr_segments(P,closed=False):
    if closed: P2=[P[-1]]+P+[P[0],P[1]]
    else: P2=[P[0]]+P+[P[-1]]
    segs=[]
    for i in range(1,len(P2)-2):
        p0,p1,p2,p3=P2[i-1],P2[i],P2[i+1],P2[i+2]
        c1=(p1[0]+(p2[0]-p0[0])/6,p1[1]+(p2[1]-p0[1])/6)
        c2=(p2[0]-(p3[0]-p1[0])/6,p2[1]-(p3[1]-p1[1])/6)
        segs.append((p1,c1,c2,p2))
    return segs
def bez(s,t):
    p1,c1,c2,p2=s; u=1-t
    return (u**3*p1[0]+3*u*u*t*c1[0]+3*u*t*t*c2[0]+t**3*p2[0], u**3*p1[1]+3*u*u*t*c1[1]+3*u*t*t*c2[1]+t**3*p2[1])
def path_d(segs,close=False):
    d="M%s %s "%(f(segs[0][0][0]),f(segs[0][0][1]))+" ".join("C%s %s %s %s %s %s"%(f(c1[0]),f(c1[1]),f(c2[0]),f(c2[1]),f(p2[0]),f(p2[1])) for p1,c1,c2,p2 in segs)
    return d+(" Z" if close else "")
def densify(segs,n=30):
    out=[]
    for s in segs:
        for k in range(n): out.append(bez(s,k/n))
    out.append(segs[-1][3]); return out
def spl(P,closed=False,n=24):
    sg=cr_segments(P,closed); return path_d(sg,closed),densify(sg,n)
def inside(pt,poly):
    x,y=pt; c=False; n=len(poly)
    for i in range(n):
        x1,y1=poly[i]; x2,y2=poly[(i+1)%n]
        if (y1>y)!=(y2>y) and x<(x2-x1)*(y-y1)/(y2-y1+1e-9)+x1: c=not c
    return c
def pl(P): return "M"+" L".join(f"{f(x)} {f(y)}" for x,y in P)

# ---------------- the archipelago: four islands (tiers of the journey) in one sea
def wob_pts(P,a,seed):
    r=random.Random(seed); return [(x+r.uniform(-a,a),y+r.uniform(-a,a)) for x,y in P]
ISL_PTS=[
 # 1 Ilk Satir Adasi (waypoints 1 .. 100): wild shore -> village
 [(150,1480),(190,1380),(290,1320),(420,1300),(540,1330),(660,1290),(780,1310),(860,1400),(880,1500),(820,1600),(700,1680),(560,1700),(440,1740),(300,1730),(200,1660),(140,1570)],
 # 2 Kutuphane Adasi (150 .. 1000): farms -> market town -> library town -> laboratories
 [(600,760),(640,640),(740,540),(880,470),(1020,440),(1160,400),(1320,420),(1450,500),(1560,600),(1600,720),(1560,840),(1480,950),(1340,1010),(1180,1040),(1040,1010),(900,1040),(760,990),(660,900)],
 # 3 Kampus Adasi (1500 .. 5000): campus city, congress square, the big harbour city
 [(1480,1380),(1530,1290),(1650,1240),(1800,1220),(1950,1250),(2100,1210),(2260,1250),(2380,1340),(2430,1450),(2400,1580),(2300,1680),(2150,1730),(2000,1770),(1850,1740),(1700,1780),(1580,1720),(1500,1600),(1470,1490)],
 # 4 Akademi Adasi (7500 .. 10000): mountains, the palace, the capital, the summit
 [(1900,640),(1960,500),(2080,380),(2240,310),(2400,250),(2580,230),(2760,260),(2920,350),(3040,480),(3080,640),(3040,800),(2940,920),(2780,1000),(2620,1040),(2460,1010),(2320,1040),(2160,1000),(2020,920),(1930,800)],
]
ISL=[]
for k,P0 in enumerate(ISL_PTS):
    d_,ds_=spl(wob_pts(P0,6,100+k),True,20); ISL.append((d_,ds_))
LANDS=[ds_ for d_,ds_ in ISL]
cd=[p for ds_ in LANDS for p in ds_]          # every coast point
def onland(pt): return any(inside(pt,ds_) for ds_ in LANDS)
def isle_of(x,y):
    for k,ds_ in enumerate(LANDS):
        if inside((x,y),ds_): return k
    return -1
# small rocky islets in open water (decoration)
ISLETS=[(1250,1260,52,28),(330,980,62,34),(2800,1330,56,30),(1750,330,72,38),(2380,1890,62,30),(560,200,52,26),(1150,1780,62,30),(3000,1100,50,28)]
isl=[]
for k,(ix,iy,rx,ry) in enumerate(ISLETS):
    r_=random.Random(300+k)
    P_=[(ix+rx*math.cos(a*math.pi/4)*r_.uniform(.8,1.15),iy+ry*math.sin(a*math.pi/4)*r_.uniform(.8,1.15)) for a in range(8)]
    isl.append(spl(P_,True,16))
RIVERS=[[(520,1310),(500,1400),(470,1470),(490,1560),(540,1640),(560,1704)],
        [(1130,432),(1110,520),(1100,620),(1115,720),(1100,820),(1120,930),(1130,1034)]]
rdense_l=[spl(r,False,30)[1] for r in RIVERS]
def rdist_river(x,y): return min(math.hypot(x-p[0],y-p[1]) for rd_ in rdense_l for p in rd_[::2])

# ---------------- main route: land path on every island, a sea lane between them
I1=[(210,1610),(300,1540),(380,1590),(470,1530),(540,1440),(620,1470),(700,1410),(790,1440),(845,1415)]
SEA1=[(900,1350),(885,1235),(825,1125),(765,1035)]
I2=[(742,968),(820,880),(900,800),(980,860),(1080,790),(1160,700),(1080,620),(1160,540),(1260,590),(1350,520),(1430,600),(1500,700),(1575,785)]
SEA2=[(1650,880),(1670,1050),(1590,1200),(1520,1295)]
I3=[(1505,1335),(1620,1400),(1720,1360),(1840,1430),(1940,1380),(2050,1450),(2150,1400),(2260,1470),(2330,1540),(2425,1445)]
SEA3=[(2490,1350),(2510,1200),(2450,1100),(2380,1050)]
I4=[(2340,1005),(2370,900),(2440,840),(2420,760),(2490,700),(2590,720),(2650,660),(2690,615)]
pts=I1+SEA1+I2+SEA2+I3+SEA3+I4
dpath,dense=spl(pts,False,40)
cum=[0]
for i in range(1,len(dense)): cum.append(cum[-1]+math.dist(dense[i],dense[i-1]))
L=cum[-1]
def at(t):
    d=t*L; lo,hi=0,len(cum)-1
    while hi-lo>1:
        m=(lo+hi)//2
        if cum[m]<d: lo=m
        else: hi=m
    r=(d-cum[lo])/max(cum[hi]-cum[lo],1e-9)
    p=(dense[lo][0]+(dense[hi][0]-dense[lo][0])*r, dense[lo][1]+(dense[hi][1]-dense[lo][1])*r)
    a=dense[max(lo-2,0)]; b=dense[min(hi+2,len(dense)-1)]
    dx,dy=b[0]-a[0],b[1]-a[1]; n=math.hypot(dx,dy) or 1
    return p,(dx/n,dy/n)
WP=[1,5,10,25,50,75,100,150,200,250,300,400,500,750,1000,1500,2000,3000,4000,5000,7500,10000]
# island 1 holds waypoints 0..6 (1..100), island 2: 7..14 (150..1000), island 3: 15..19 (1500..5000), island 4: 20..21 (7500, 10000);
# the steps 100->150, 1000->1500 and 5000->7500 are the sea crossings (the ship marker sails there)
_dd=lambda q: cum[min(range(len(dense)),key=lambda i:math.dist(dense[i],q))]
D=[(_dd(I[0]),_dd(I[-1])) for I in (I1,I2,I3,I4)]
WPD=[D[0][0]+(D[0][1]-D[0][0])*j/6 for j in range(7)]+[D[1][0]+(D[1][1]-D[1][0])*j/7 for j in range(8)]+[D[2][0]+(D[2][1]-D[2][0])*j/4 for j in range(5)]+[D[3][0],D[3][1]]
wpos=[at(d/L) for d in WPD]
if "-v" in sys.argv: print([(i,round(p[0]),round(p[1])) for i,(p,_) in enumerate(wpos)])
# small wave marks beside the sea lanes
lane=""
for a_,b_ in [(D[0][1],D[1][0]),(D[1][1],D[2][0]),(D[2][1],D[3][0])]:
    for k,d in enumerate(range(int(a_)+40,int(b_)-30,38)):
        (px,py),tn=at(d/L); nx_,ny_=-tn[1],tn[0]; sd=11 if k%2==0 else -11
        lane+=f'<path d="M{f(px+nx_*sd-6)} {f(py+ny_*sd)} q3 -3.5 6 0 t6 0" class="wv"/>'

# ---------------- secondary tracks (dotted) and roads that widen and double up as the land develops
tracks=[
 [(330,1495),(322,1520),(300,1540)],
 [(600,1540),(590,1490),(545,1442)],
 [(775,1530),(780,1480),(790,1442)],
 [(470,1400),(480,1470)],
]
ROADS=[
 ([(860,935),(960,925),(1060,890),(1170,850),(1230,845)],2.4),
 ([(1230,845),(1280,780),(1320,700),(1345,640)],3.0),
 ([(1240,520),(1235,600),(1195,690),(1205,770),(1235,830)],3.0),
 ([(1345,640),(1395,690),(1400,725)],3.2),
 ([(1790,1450),(1880,1470),(1980,1480),(2070,1490)],4.0),
 ([(2070,1490),(2160,1520),(2250,1560)],4.6),
 ([(1790,1450),(1720,1400),(1640,1405)],4.0),
 ([(2340,790),(2400,800),(2440,820)],5.0),
 ([(2490,705),(2580,690),(2690,615)],5.4),
 ([(2690,615),(2760,600),(2850,590)],6.2),
]
def rd_offs(P,w):
    A=[];B=[];n=len(P)
    for i,p in enumerate(P):
        a=P[max(i-1,0)]; b=P[min(i+1,n-1)]
        dx,dy=b[0]-a[0],b[1]-a[1]; m=math.hypot(dx,dy) or 1
        nx,ny=-dy/m,dx/m
        A.append((p[0]+nx*w,p[1]+ny*w)); B.append((p[0]-nx*w,p[1]-ny*w))
    return A,B
tdense=[]; tpaths=[]; roads_svg=""
for tr in tracks:
    d,ds=spl(tr,False,14); tpaths.append(d); tdense+=ds
for P_,hw in ROADS:
    d,ds=spl(P_,False,14); tdense+=ds
    A_,B_=rd_offs(ds[::2],hw)
    roads_svg+=f'<path d="{pl(A_)}" class="ln"/><path d="{pl(B_)}" class="ln"/>'
    if hw>=4.5: roads_svg+=f'<path d="{pl(ds[::2])}" class="nl" stroke-dasharray="6 5"/>'
rd2=dense[::2]; td2=tdense[::2]
def rdist(x,y): return min(math.hypot(x-p[0],y-p[1]) for p in rd2)
def tdist(x,y): return min(math.hypot(x-p[0],y-p[1]) for p in td2)

# ---------------- label curves (textPath)
LABELS=[]  # id,pts,text,size,spacing
def addlabel(pts_,text,size=15,sp=6,op=1.0):
    LABELS.append((pts_,text,size,sp,op))
lblpts=[]

objs=[]; excl=[]; mfoot=[]
def blocked(x,y,r=0,rt=12,tr=9,coastd=14):
    if not onland((x,y)): return True
    if rdist(x,y)<rt+r: return True
    if tdist(x,y)<tr+r: return True
    if rdist_river(x,y)<30+r: return True
    for ex,ey,er in excl:
        if math.hypot(x-ex,y-ey)<er+r: return True
    return False
def nearcoast(x,y,d=16): return min(math.hypot(x-p[0],y-p[1]) for p in cd[::2])<d
def poly(ps,cls="ln",fill="var(--surf)",close=True):
    d="M"+" L".join(f"{f(x)} {f(y)}" for x,y in ps)+(" Z" if close else "")
    return f'<path d="{d}" class="{cls}" fill="{fill}"/>'
def wob(ps,a=.6): return [(jit(x,a),jit(y,a)) for x,y in ps]
def box(cx,cy,a,b,h,hatch=True):
    B=(cx,cy); R=(cx+a*S3,cy-a*.5); Lf=(cx-b*S3,cy-b*.5); K=(R[0]+Lf[0]-B[0],R[1]+Lf[1]-B[1])
    up=lambda p:(p[0],p[1]-h)
    s=poly([Lf,B,up(B),up(Lf)])+poly([B,R,up(R),up(B)])
    if hatch: s+=poly([B,R,up(R),up(B)],"nl","url(#hA)")
    s+=poly([up(B),up(R),up(K),up(Lf)])
    return s,dict(B=B,R=R,L=Lf,K=K,uB=up(B),uR=up(R),uL=up(Lf),uK=up(K))
def cyl(cx,cy,r,h,hatch=True):
    ry=r*.5
    s=f'<path d="M{f(cx-r)} {f(cy)} L{f(cx-r)} {f(cy-h)} A{f(r)} {f(ry)} 0 0 1 {f(cx+r)} {f(cy-h)} L{f(cx+r)} {f(cy)} A{f(r)} {f(ry)} 0 0 1 {f(cx-r)} {f(cy)} Z" class="ln" fill="var(--surf)"/>'
    if hatch: s+=f'<path d="M{f(cx+r*.25)} {f(cy+ry*.97)} A{f(r)} {f(ry)} 0 0 0 {f(cx+r)} {f(cy)} L{f(cx+r)} {f(cy-h)} L{f(cx+r*.25)} {f(cy-h+ry*.97)} Z" class="nl" fill="url(#hA)"/>'
    s+=f'<ellipse cx="{f(cx)}" cy="{f(cy-h)}" rx="{f(r)}" ry="{f(ry)}" class="ln" fill="var(--surf)"/>'
    return s

# ---------------- trees (compact)
def tree(x,y,s):
    if random.random()<.62:
        d=(f"M{f(x)} {f(y)} L{f(x)} {f(y-s*.22)} M{f(x-.34*s)} {f(y-.2*s)} L{f(x)} {f(y-.62*s)} L{f(x+.34*s)} {f(y-.2*s)} Z "
           f"M{f(x-.28*s)} {f(y-.46*s)} L{f(x)} {f(y-.94*s)} L{f(x+.28*s)} {f(y-.46*s)} Z")
        return f'<path d="{d}" class="tr" style="fill:var(--surf)"/>'
    r=s*.36
    d=(f"M{f(x)} {f(y)} L{f(x)} {f(y-s*.3)} M{f(x-r)} {f(y-.3*s)} a{f(r*.7)} {f(r*.7)} 0 0 1 {f(r*.5)} {f(-r*1.2)} a{f(r*.8)} {f(r*.8)} 0 0 1 {f(r*1.0)} {f(-.1*r)} a{f(r*.7)} {f(r*.7)} 0 0 1 {f(r*.5)} {f(r*1.3)} Z")
    return f'<path d="{d}" class="tr" style="fill:var(--surf)"/>'
def forest(cx,cy,rx,ry,sx=9.5,sy=7.5,seed=0):
    rnd=random.Random(seed+int(cx))
    ph=[rnd.uniform(0,6.28) for _ in range(3)]
    n=0
    y=cy-ry
    while y<cy+ry:
        x=cx-rx
        while x<cx+rx:
            px=x+rnd.uniform(-3,3); py=y+rnd.uniform(-2.5,2.5)
            ang=math.atan2((py-cy)/ry,(px-cx)/rx)
            k=1+.12*math.sin(3*ang+ph[0])+.09*math.sin(5*ang+ph[1])
            d=math.hypot((px-cx)/rx,(py-cy)/ry)
            if d<k*(.92+rnd.uniform(-.06,.06)) and not blocked(px,py,0,10,7) and not nearcoast(px,py,14) and not lblblock(px,py):
                objs.append((py,tree(px,py,rnd.uniform(11,15)))); n+=1
            x+=sx
        y+=sy
    return n
def lblblock(x,y):
    return any(abs(x-a)<14 and abs(y-b)<9 for a,b in lblpts)

# ---------------- mountains & hills
def jag(p0,p1,n,amp):
    out=[]
    for i in range(n+1):
        t=i/n; x=p0[0]+(p1[0]-p0[0])*t; y=p0[1]+(p1[1]-p0[1])*t
        if 0<i<n: x+=random.uniform(-amp,amp); y+=random.uniform(-amp,amp)*.8
        out.append((x,y))
    return out
def mountain(x,y,w,h,twin=True,reg=True):
    sk=random.uniform(-.1,.1)*w
    P=(x+sk,y-h); Lb=(x-w/2,y); Rb=(x+w/2,y)
    left=jag(Lb,P,8,h*.04); right=jag(P,Rb,8,h*.04)
    if twin and w>110:
        sp=(x+w*.28,y-h*.58); right=jag(P,(x+w*.12,y-h*.5),3,h*.035)+jag((x+w*.12,y-h*.5),sp,2,h*.03)[1:]+jag(sp,Rb,5,h*.04)[1:]
    s=poly(left+right[1:]+[(x+w*.25,y+4),(x-w*.2,y+5)])
    cl=jag(P,(x+w*.06,y+2),9,w*.022)
    shad=[P]+right[1:]+[(x+w*.22,y+4)]+cl[::-1][:-1]
    s+=poly(shad,"nl","url(#hA)")
    s+=poly([P]+right[1:5]+cl[4:0:-1],"nl","url(#hB)")
    s+='<path d="M'+" L".join(f"{f(a)} {f(b)}" for a,b in cl)+'" class="ln"/>'
    for t in (.2,.42,.62):
        px=left[int(len(left)*t)]
        q=jag(px,(px[0]-w*.07,px[1]+h*.42),3,h*.03)
        s+='<path d="M'+" L".join(f"{f(a)} {f(b)}" for a,b in q)+'" class="nl"/>'
    if h>85:
        s+=f'<path d="M{f(P[0]-w*.09)} {f(P[1]+h*.22)} l{f(w*.03)} {f(-h*.05)} l{f(w*.04)} {f(h*.07)} l{f(w*.04)} {f(-h*.05)} l{f(w*.04)} {f(h*.07)}" class="nl"/>'
    s+=f'<path d="M{f(x-w*.58)} {f(y+4)} q{f(w*.3)} {f(5)} {f(w*.62)} {f(1)} M{f(x+w*.1)} {f(y+8)} q{f(w*.25)} {f(-3)} {f(w*.5)} {f(-2)}" class="nl"/>'
    objs.append((y,s)); mfoot.append((x,y-h*.3,w*.48))
    return P
def volcano(x,y,w,h):
    P=(x,y-h)
    l=jag((x-w/2,y),(x-w*.07,y-h),9,h*.025); r=jag((x+w*.07,y-h),(x+w/2,y),9,h*.025)
    s=poly(l+[(x+w*.07,y-h+2)]+r[::1][:-0 or None]+[(x+w*.25,y+5),(x-w*.2,y+6)])
    sh=[(x+w*.0,y-h+2),(x+w*.07,y-h)]+r[1:]+[(x+w*.2,y+5),(x+w*.05,y+3)]+jag((x+w*.05,y+3),(x-w*.02,y-h+3),10,w*.02)[1:-1]
    s+=poly(sh,"nl","url(#hA)")+poly(sh[:8],"nl","url(#hB)")
    s+=f'<path d="M{f(x-w*.07)} {f(y-h)} q{f(w*.07)} {f(6)} {f(w*.14)} 0" class="ln"/>'
    for t in (-.3,-.18,-.08):
        s+=f'<path d="M{f(x+t*w)} {f(y-h*.82)} q{f(t*w*.4)} {f(h*.3)} {f(t*w*.9)} {f(h*.7)}" class="nl"/>'
    s+=f'<path d="M{f(x)} {f(y-h-4)} c{f(-14)} {f(-14)} {f(10)} {f(-22)} {f(-4)} {f(-38)} c{f(-10)} {f(-12)} {f(16)} {f(-16)} {f(8)} {f(-34)}" class="nl" style="stroke-opacity:.5"/>'
    objs.append((y,s)); mfoot.append((x,y-h*.35,w*.5))
def hill(x,y,w,h):
    s=f'<path d="M{f(x-w)} {f(y)} Q{f(x-w*.3)} {f(y-h*1.6)} {f(x+w*.1)} {f(y-h)} Q{f(x+w*.6)} {f(y-h*.6)} {f(x+w)} {f(y)} Z" class="ln" style="fill:var(--surf)"/>'
    for i in range(5):
        t=.1+i*.15
        s+=f'<path d="M{f(x+w*t)} {f(y-h*(.9-t*.7))} l{f(w*.1)} {f(h*.35)}" class="nl"/>'
    objs.append((y,s)); mfoot.append((x,y-h*.4,w*.8))
def rock(x,y,s=5):
    d=f"M{f(x-s)} {f(y)} l{f(s*.4)} {f(-s*.8)} l{f(s*.9)} {f(-s*.3)} l{f(s*.8)} {f(s*.8)} l{f(s*.1)} {f(s*.4)} Z M{f(x+s*.1)} {f(y-s*.9)} l{f(s*.3)} {f(s*.9)}"
    return f'<path d="{d}" class="nl" style="fill:var(--surf)"/>'
def massif(cx,cy,n,spread,hmin,hmax,wmin,wmax):
    pk=[]
    for i in range(n):
        pk.append((cx+random.uniform(-spread,spread),cy+random.uniform(-22,22),random.uniform(wmin,wmax),random.uniform(hmin,hmax)))
    for x,y,w,h in sorted(pk,key=lambda p:p[1]):
        if onland((x,y)) and not nearcoast(x,y,20) and rdist(x,y)>30 and rdist(x,y-h*.5)>18 and tdist(x,y)>8 and rdist_river(x,y)>34: mountain(x,y,w,h)

# ---------------- landmarks (small settlement symbols)
def lm_library(x,y):
    s,g=box(x,y,64,46,30); out=s
    Lf=g['L'];B=g['B']
    for i in range(1,6):
        t=i/6; px=Lf[0]+(B[0]-Lf[0])*t; py=Lf[1]+(B[1]-Lf[1])*t
        out+=f'<path d="M{f(px)} {f(py-2)} L{f(px)} {f(py-28)}" class="ln"/>'
    apex=((g['uL'][0]+g['uB'][0])/2-3,(g['uL'][1]+g['uB'][1])/2-16)
    back=(apex[0]+(g['uK'][0]-g['uL'][0]),apex[1]+(g['uK'][1]-g['uL'][1]))
    out+=poly([g['uL'],apex,g['uB']])+f'<path d="M{f(apex[0])} {f(apex[1])} L{f(back[0])} {f(back[1])} L{f(g["uK"][0])} {f(g["uK"][1])}" class="ln" fill="none"/>'
    out+=poly([g['uB'],apex,back,g['uR']],"nl","url(#hA)")
    out+=f'<path d="M{f(B[0]-30)} {f(B[1]+3)} l{f(30)} {f(14)} l{f(40)} {f(-20)}" class="nl"/>'
    objs.append((y,out))
def lm_lab(x,y):
    s,g=box(x,y,58,40,28); out=s
    for i in range(1,4):
        t=i/4; px=g['L'][0]+(g['B'][0]-g['L'][0])*t; py=g['L'][1]+(g['B'][1]-g['L'][1])*t
        out+=f'<path d="M{f(px-3)} {f(py-9)} l{f(6)} {f(3)} l0 {f(-10)} l{f(-6)} {f(-3)} Z" class="nl" fill="none"/>'
    s2,g2=box(x+44,y-6,24,22,16); out+=s2
    out+=cyl(x-6,y-44,4,22,False)
    out+=f'<path d="M{f(x-6)} {f(y-68)} q{f(-7)} {f(-8)} {f(1)} {f(-14)} q{f(8)} {f(-6)} {f(-2)} {f(-13)}" class="nl" fill="none"/>'
    objs.append((y+4,out))
def lm_campus(x,y):
    s0,g0=box(x+34,y+16,54,22,20); out=s0
    s,g=box(x,y,22,22,66); out+=s
    top=(g['uB'][0],g['uB'][1]-26)
    out+=poly([g['uL'],top,g['uB']])+poly([g['uB'],top,g['uR']])+poly([g['uB'],top,g['uR']],"nl","url(#hA)")
    cx=(g['L'][0]+g['B'][0])/2; cy=(g['L'][1]+g['B'][1])/2-40
    out+=f'<circle cx="{f(cx)}" cy="{f(cy)}" r="6" class="ln" fill="var(--surf)"/><path d="M{f(cx)} {f(cy)} l0 {f(-4)} M{f(cx)} {f(cy)} l{f(3)} {f(1.5)}" class="ln"/>'
    out+=f'<path d="M{f(top[0])} {f(top[1])} l0 {f(-12)} l{f(7)} {f(2)} l{f(-7)} {f(2)}" class="ln"/>'
    objs.append((y+16,out))
def lm_obs(x,y):
    out=cyl(x,y,22,30)+f'<path d="M{f(x-22)} {f(y-30)} A22 25 0 0 1 {f(x+22)} {f(y-30)} Z" class="ln" fill="var(--surf)"/>'
    out+=f'<path d="M{f(x+6)} {f(y-30)} A22 25 0 0 1 {f(x+22)} {f(y-30)} Z" class="nl" fill="url(#hA)"/>'
    out+=f'<path d="M{f(x-6)} {f(y-30)} Q{f(x-8)} {f(y-45)} {f(x+2)} {f(y-53)} Q{f(x+8)} {f(y-45)} {f(x+8)} {f(y-30)}" class="ln" fill="var(--surf)"/>'
    out+=f'<path d="M{f(x-4)} {f(y-52)} L{f(x-26)} {f(y-74)} M{f(x+4)} {f(y-52)} L{f(x-20)} {f(y-78)} M{f(x-26)} {f(y-74)} L{f(x-20)} {f(y-78)}" class="ln"/>'
    objs.append((y+6,out))
def lm_press(x,y):
    s,g=box(x,y,66,40,26); out=s
    n=3
    for i in range(n):
        a=(g['uL'][0]+(g['uB'][0]-g['uL'][0])*(i+.5)/n,g['uL'][1]+(g['uB'][1]-g['uL'][1])*(i+.5)/n-14)
        b=(g['uL'][0]+(g['uB'][0]-g['uL'][0])*(i+1)/n,g['uL'][1]+(g['uB'][1]-g['uL'][1])*(i+1)/n)
        c=(g['uL'][0]+(g['uB'][0]-g['uL'][0])*i/n,g['uL'][1]+(g['uB'][1]-g['uL'][1])*i/n)
        out+=poly([c,a,b])
    out+=cyl(x+36,y-30,5,40,False)
    out+=f'<path d="M{f(x+36)} {f(y-72)} q{f(8)} {f(-7)} {f(-1)} {f(-12)} q{f(-8)} {f(-5)} {f(2)} {f(-11)}" class="nl" fill="none"/>'
    # pier
    out+=f'<path d="M{f(x+60)} {f(y+14)} l{f(40)} {f(20)} M{f(x+66)} {f(y+11)} l{f(40)} {f(20)} M{f(x+72)} {f(y+18)} l{f(4)} {f(9)} M{f(x+84)} {f(y+24)} l{f(4)} {f(9)} M{f(x+96)} {f(y+30)} l{f(4)} {f(9)}" class="ln"/>'
    objs.append((y+2,out))
def lm_castle(x,y):
    s,g=box(x+22,y-14,80,54,34); out=s
    s2,g2=box(x,y,40,40,62); out+=s2
    def cren(p0,p1,n):
        o=""
        for i in range(n):
            t=(i+.15)/n; t2=(i+.7)/n
            xa=p0[0]+(p1[0]-p0[0])*t; ya=p0[1]+(p1[1]-p0[1])*t
            xb=p0[0]+(p1[0]-p0[0])*t2; yb=p0[1]+(p1[1]-p0[1])*t2
            o+=poly([(xa,ya),(xa,ya-6),(xb,yb-6),(xb,yb)])
        return o
    out+=cren(g2['uL'],g2['uB'],4)+cren(g2['uB'],g2['uR'],4)+cren(g['uL'],(g['uB'][0]-6,g['uB'][1]+3),6)
    gx=(g2['L'][0]+g2['B'][0])/2; gy=(g2['L'][1]+g2['B'][1])/2
    out+=f'<path d="M{f(gx-5)} {f(gy+1)} L{f(gx-5)} {f(gy-14)} A5 5 0 0 1 {f(gx+5)} {f(gy-14)} L{f(gx+5)} {f(gy+1)}" class="ln" fill="url(#hA)"/>'
    for tx,ty,tr,th in ((x-46,y+12,12,70),(x+58,y+8,11,56)):
        out+=cyl(tx,ty,tr,th)
        out+=poly([(tx-tr-3,ty-th),(tx,ty-th-30),(tx+tr+3,ty-th)])
        out+=poly([(tx+1,ty-th-28),(tx+tr+3,ty-th),(tx+1,ty-th+2)],"nl","url(#hA)")
    out+=f'<path d="M{f(x-46)} {f(y-100)} l0 {f(-14)} l{f(10)} {f(3)} l{f(-10)} {f(3)}" class="ln"/>'
    objs.append((y+12,out))
def lm_tower(x,y):
    s,g=box(x,y,16,16,52); out=s
    top=(g['uB'][0],g['uB'][1]-18)
    out+=poly([g['uL'],top,g['uB']])+poly([g['uB'],top,g['uR']],"nl","url(#hA)")+poly([g['uB'],top,g['uR']],"ln","none")
    objs.append((y,out))
def cottage(x,y):
    s,g=box(x,y,16,12,9)
    ap=((g['uL'][0]+g['uB'][0])/2,(g['uL'][1]+g['uB'][1])/2-8)
    bk=(ap[0]+g['uK'][0]-g['uL'][0],ap[1]+g['uK'][1]-g['uL'][1])
    s+=poly([g['uL'],ap,g['uB']])+poly([g['uB'],ap,bk,g['uR']],"nl","url(#hA)")+poly([g['uB'],ap,bk,g['uR']],"ln","none")
    objs.append((y,s))
def field(cx,cy,a,b,n=7):
    B=(cx,cy); R=(cx+a*S3,cy-a*.5); Lf=(cx-b*S3,cy-b*.5); K=(R[0]+Lf[0]-B[0],R[1]+Lf[1]-B[1])
    s=poly(wob([B,R,K,Lf],.5),"nl","none")
    for i in range(1,n):
        t=i/n
        p=(Lf[0]+(B[0]-Lf[0])*t,Lf[1]+(B[1]-Lf[1])*t); q=(K[0]+(R[0]-K[0])*t,K[1]+(R[1]-K[1])*t)
        s+=f'<path d="M{f(p[0])} {f(p[1])} L{f(q[0])} {f(q[1])}" class="fl"/>'
    objs.append((cy-20,s))
def house(x,y,a=16,b=12,h=9,roof=8):
    s,g=box(x,y,a,b,h)
    ap=((g['uL'][0]+g['uB'][0])/2,(g['uL'][1]+g['uB'][1])/2-roof)
    bk=(ap[0]+g['uK'][0]-g['uL'][0],ap[1]+g['uK'][1]-g['uL'][1])
    s+=poly([g['uL'],ap,g['uB']])+poly([g['uB'],ap,bk,g['uR']],"nl","url(#hA)")+poly([g['uB'],ap,bk,g['uR']],"ln","none")
    objs.append((y,s))
def block(x,y,a,b,h,spire=0,win=True):
    # a tall building: windows on the left face, optionally a pointed roof
    s,g=box(x,y,a,b,h); L_,B_=g['L'],g['B']
    if win:
        for k in range(1,int(h/11)+1):
            p=(L_[0]+(B_[0]-L_[0])*.2,L_[1]+(B_[1]-L_[1])*.2-11*k+3); q=(L_[0]+(B_[0]-L_[0])*.8,L_[1]+(B_[1]-L_[1])*.8-11*k+3)
            s+=f'<path d="M{f(p[0])} {f(p[1])} L{f(q[0])} {f(q[1])}" class="nl" stroke-dasharray="2 2.5"/>'
    if spire:
        top=((g['uB'][0]+g['uK'][0])/2,(g['uB'][1]+g['uK'][1])/2-spire)
        s+=poly([g['uL'],top,g['uB']])+poly([g['uB'],top,g['uR']],"nl","url(#hA)")+poly([g['uB'],top,g['uR']],"ln","none")
    objs.append((y,s))
def dome(x,y,r,h,spire=True):
    out=cyl(x,y,r,h)
    out+=f'<path d="M{f(x-r)} {f(y-h)} A{f(r)} {f(r*1.15)} 0 0 1 {f(x+r)} {f(y-h)} Z" class="ln" style="fill:var(--surf)"/>'
    out+=f'<path d="M{f(x+r*.3)} {f(y-h)} A{f(r)} {f(r*1.15)} 0 0 1 {f(x+r)} {f(y-h)} Z" class="nl" style="fill:url(#hA)"/>'
    if spire: out+=f'<path d="M{f(x)} {f(y-h-r*1.1)} l0 {f(-9)} l{f(5)} {f(1.5)} l{f(-5)} {f(1.5)}" class="ln"/>'
    objs.append((y+1,out))
def windmill(x,y):
    out=f'<path d="M{f(x-7)} {f(y)} L{f(x-4)} {f(y-24)} L{f(x+4)} {f(y-24)} L{f(x+7)} {f(y)} Z" class="ln" style="fill:var(--surf)"/>'
    out+=f'<path d="M{f(x-4)} {f(y-24)} L{f(x)} {f(y-30)} L{f(x+4)} {f(y-24)}" class="ln" style="fill:var(--surf)"/>'
    for ang in (20,110,200,290):
        ca,sa=math.cos(math.radians(ang)),math.sin(math.radians(ang))
        out+=f'<path d="M{f(x)} {f(y-24)} l{f(ca*20)} {f(sa*20)} l{f(-sa*4)} {f(ca*4)} l{f(-ca*20)} {f(-sa*20)}" class="nl"/>'
    objs.append((y,out))
def silo(x,y):
    out=cyl(x,y,5,22)+f'<path d="M{f(x-5)} {f(y-22)} q{f(5)} {f(-8)} {f(10)} 0" class="ln"/>'
    objs.append((y,out))
def wall(cx,cy,a,b,h=9):
    B=(cx,cy); R=(cx+a*S3,cy-a*.5); Lf=(cx-b*S3,cy-b*.5); K=(R[0]+Lf[0]-B[0],R[1]+Lf[1]-B[1])
    up=lambda p,k=h:(p[0],p[1]-k)
    def side(p,q,k,y):
        o=poly([p,q,up(q,k),up(p,k)])
        n=max(3,int(math.hypot(q[0]-p[0],q[1]-p[1])/10))
        for i in range(n):  # merlons
            t1=(i+.2)/n; t2=(i+.65)/n
            xa=p[0]+(q[0]-p[0])*t1; ya=p[1]+(q[1]-p[1])*t1-k; xb=p[0]+(q[0]-p[0])*t2; yb=p[1]+(q[1]-p[1])*t2-k
            o+=poly([(xa,ya),(xa,ya-3.5),(xb,yb-3.5),(xb,yb)])
        objs.append((y,o))
    side(Lf,K,h,K[1]-3); side(K,R,h,K[1]-3)
    side(Lf,B,h*.7,B[1]+2); side(B,R,h*.7,B[1]+2)
    for p in (Lf,K,R,B):
        o=cyl(p[0],p[1],4.5,h+8)+poly([(p[0]-6,p[1]-h-8),(p[0],p[1]-h-19),(p[0]+6,p[1]-h-8)])
        objs.append((p[1]+2,o))
def cluster(cx,cy,n,rx,ry,hs=(8,12),sz=(13,19),seed=0,mind=24):
    rnd=random.Random(seed); put=[]; tries=0
    while len(put)<n and tries<400:
        tries+=1
        x=cx+rnd.uniform(-rx,rx); y=cy+rnd.uniform(-ry,ry)
        if (x-cx)**2/rx**2+(y-cy)**2/ry**2>1 or blocked(x,y,6,12,6): continue
        if any(math.hypot(x-a,(y-b)*1.4)<mind for a,b in put): continue
        put.append((x,y)); a_=rnd.uniform(*sz); house(x,y,a_,a_*.75,rnd.uniform(*hs),rnd.uniform(6,10))
    return put
def grid_town(cx,cy,nx,ny,step,hs=(10,22),seed=0,spire_p=.25,skip=.12):
    # isometric block grid: tall buildings the denser/bigger the town is
    rnd=random.Random(seed)
    cells=[]
    for i in range(nx):
        for j in range(ny):
            cells.append((cx+(i-j)*S3*step,cy-(i+j)*.5*step))
    for x,y in cells:
        if rnd.random()<skip or blocked(x,y,8,10,5): continue
        a_=rnd.uniform(step*.38,step*.55); h=rnd.uniform(*hs)
        if h>16 and rnd.random()<.5: block(x,y,a_,a_*.85,h,spire=rnd.choice([0,0,10,16]) if rnd.random()<spire_p else 0)
        else: house(x,y,a_,a_*.8,h*.7,rnd.uniform(6,10))
def lm_palace(x,y):
    s,g=box(x,y,96,40,34); out=s
    for i in range(1,8):
        t=i/8; px=g['L'][0]+(g['B'][0]-g['L'][0])*t; py=g['L'][1]+(g['B'][1]-g['L'][1])*t
        out+=f'<path d="M{f(px)} {f(py-3)} L{f(px)} {f(py-30)}" class="nl"/>'
    objs.append((y,out))
    cxm=(g['uB'][0]+g['uK'][0])/2; cym=(g['uB'][1]+g['uK'][1])/2
    dome(cxm,cym+4,17,16)
    for sx in (g['uL'][0]+6,g['uR'][0]-6):
        sy=g['uL'][1]+4 if sx<cxm else g['uR'][1]+4
        o=cyl(sx,sy+10,5.5,26)+poly([(sx-8,sy-16),(sx,sy-34),(sx+8,sy-16)])
        objs.append((sy+12,o))
    objs.append((y+14,f'<path d="M{f(x-26)} {f(y+7)} l{f(30)} {f(15)} l{f(44)} {f(-22)} M{f(x-18)} {f(y+11)} l{f(26)} {f(13)} l{f(38)} {f(-19)}" class="nl"/>'))
def lm_square(x,y,a=70):
    # a paved square with a hall (domed), flag poles and a fountain
    B=(x,y); R=(x+a*S3,y-a*.5); Lf=(x-a*S3,y-a*.5); K=(R[0]+Lf[0]-B[0],R[1]+Lf[1]-B[1])
    objs.append((K[1]-30,poly([B,R,K,Lf],"nl","none")+poly([(x,y-5),(x+a*.8*S3,y-a*.5-1),(x,y-a*.9+2),(x-a*.8*S3,y-a*.5-1)],"nl","none")))
    objs.append((y-a*.5,f'<ellipse cx="{f(x)}" cy="{f(y-a*.5)}" rx="9" ry="4.5" class="ln" style="fill:var(--surf)"/><path d="M{f(x)} {f(y-a*.5)} l0 {f(-9)} m-3 {f(2)} q3 {f(-6)} 6 0" class="nl"/>'))
    for dx in (-a*.7*S3,a*.7*S3):
        objs.append((y-a*.5+8,f'<path d="M{f(x+dx)} {f(y-a*.5+8)} l0 {f(-26)} l{f(8)} {f(2.5)} l{f(-8)} {f(2.5)}" class="ln"/>'))
SC=.68
PLACED=[]
def settle(name,fn,x,y,ldy,r=50,lx=0,sc=SC,size=12):
    # `name` is the label key (see the jr.l_* texts of ui/i18n.js)
    n0=len(objs); fn(x,y)
    for i in range(n0,len(objs)):
        objs[i]=(objs[i][0],f'<g transform="translate({f(x)} {f(y)}) scale({sc}) translate({f(-x)} {f(-y)})">{objs[i][1]}</g>')
    excl.append((x,y-18,r)); PLACED.append((name,x+lx,y+ldy,size))

# ---------------- main build of land content: every island is a tier, the land develops from island to island
BIG=(2930,500,280,230)   # the one big summit of Akademi Adasi (x, base y, width, height)
excl.append((BIG[0],BIG[1]-110,150)); mfoot.append((BIG[0],BIG[1]-110,140))

# ===== island 1, Ilk Satir Adasi: a lone hut, the cove, Taslak Koyu (hamlet), Kaynakca Ormani, Okuma Odasi
house(330,1495,13,10,8,7); excl.append((330,1495,22))
PLACED.append(("cove",262,1676,11))
cluster(600,1580,8,62,28,seed=3,mind=19); excl.append((600,1580,46)); PLACED.append(("draft",600,1632,11))
cluster(760,1535,4,40,16,seed=5); house(805,1540,26,18,14,12); excl.append((780,1540,50)); PLACED.append(("reading",780,1584,11))

# ===== island 2, Kutuphane Adasi: Dipnot Ciftlikleri, Hakem Koprusu (walled market town), Kutuphane Kasabasi, Laboratuvar Vadisi
for fx,fy in [(860,935),(990,930)]: house(fx,fy,22,16,12,10); silo(fx+30,fy+4)
windmill(930,905); house(900,935,18,13,10,8)
excl.extend([(860,935,38),(990,930,38),(930,905,24),(900,935,24)]); PLACED.append(("farms",930,988,11))
wall(1285,905,150,92,9)
grid_town(1215,893,7,5,23,hs=(9,16),seed=7,skip=.12)
excl.append((1285,835,96)); PLACED.append(("referee_bridge",1215,800,12))
settle("library_town",lm_library,1245,492,34,r=66,sc=.82,size=12)
grid_town(1150,505,6,4,22,hs=(11,20),seed=9,skip=.1)
grid_town(1350,470,4,3,22,hs=(11,20),seed=19,skip=.12)
settle("lab_vale",lm_lab,1395,740,42,r=56,sc=.8,size=12)
settle("",lm_lab,1330,660,0,r=36,sc=.7); PLACED.pop()
grid_town(1450,800,4,3,22,hs=(11,18),seed=11,skip=.15)

# ===== island 3, Kampus Adasi: Kampus Sehri, Kongre Meydani, Yayinevi Limani (a big harbour city)
settle("campus_city",lm_campus,1790,1452,44,r=66,sc=.9,size=13)
grid_town(1690,1480,6,4,24,hs=(15,28),seed=13,skip=.06)
grid_town(1900,1530,6,4,24,hs=(15,28),seed=14,skip=.06)
grid_town(1790,1330,5,3,24,hs=(15,26),seed=15,skip=.1)
lm_square(2070,1520,66); excl.append((2070,1490,74)); PLACED.append(("congress",2070,1568,13))
hx,hy=2070,1440
s_,g_=box(hx,hy,56,34,28); objs.append((hy,s_)); dome((g_['uB'][0]+g_['uK'][0])/2,(g_['uB'][1]+g_['uK'][1])/2+3,14,12)
for bx,by,ba,bh in [(1990,1440,22,42),(2150,1440,22,46),(1980,1540,24,36),(2160,1550,24,40),(2030,1385,24,50),(2125,1385,24,52),(2215,1500,22,38)]:
    if not blocked(bx,by,8,10,5): block(bx,by,ba,ba*.85,bh,spire=14 if bh>44 else 0)
excl.append((2070,1450,110))
lm_press(2290,1596); excl.append((2300,1590,74)); PLACED.append(("harbour",2290,1648,14))
for qx,qy in [(2220,1585),(2250,1550),(2345,1605),(2372,1565)]: block(qx,qy,18,14,22,spire=0)
grid_town(2180,1610,6,4,22,hs=(16,30),seed=21,skip=.08)
grid_town(2340,1500,3,3,22,hs=(16,30),seed=22,skip=.1)

# ===== island 4, Akademi Adasi: Ansiklopedi Sarayi, Akademi Baskenti, Gozlemevi Zirvesi on the summit
lm_palace(2330,782); excl.append((2330,765,84)); PLACED.append(("palace",2330,826,14))
grid_town(2280,900,3,3,22,hs=(18,34),seed=51,skip=.1,spire_p=.5)
for gx in (2200,2480):
    objs.append((850,poly([(gx,856),(gx+24*S3,844),(gx,832),(gx-24*S3,844)],"nl","none")+poly([(gx,851),(gx+15*S3,843),(gx,835),(gx-15*S3,843)],"nl","none")))
CAP=(2790,614)
wall(CAP[0]+10,CAP[1]+54,120,80,12)
grid_town(CAP[0]-110,CAP[1]+34,8,6,21,hs=(24,50),seed=31,skip=.04,spire_p=.6)
for dx,dy,r_,h_ in [(-6,-4,18,30),(52,10,13,22),(-72,16,12,20)]: dome(CAP[0]+dx,CAP[1]+dy,r_,h_)
for dx,dy,h_ in [(18,-10,72),(-40,-2,64),(82,0,58)]: block(CAP[0]+dx,CAP[1]+dy,16,14,h_,spire=22)
excl.append((CAP[0],CAP[1]+10,118)); PLACED.append(("capital",CAP[0]-6,CAP[1]+92,15))
P_=mountain(*BIG,True)
n0=len(objs); lm_obs(P_[0]+2,P_[1]+16)
for i in range(n0,len(objs)):
    objs[i]=(BIG[1]+2,f'<g transform="translate({f(P_[0]+2)} {f(P_[1]+16)}) scale(.55) translate({f(-P_[0]-2)} {f(-P_[1]-16)})">{objs[i][1]}</g>')
# two landmarks (labels only) on the long way from the harbour to the capital
def lm_gate(x,y):
    block(x-30,y,14,12,44,spire=14); block(x+30,y,14,12,44,spire=14)
    objs.append((y+2,f'<path d="M{f(x-24)} {f(y-38)} Q{f(x)} {f(y-62)} {f(x+24)} {f(y-38)}" class="ln" style="fill:none"/><path d="M{f(x-22)} {f(y+2)} q22 10 44 0" class="nl"/>'))
settle("tower_index",lm_tower,2515,872,40,r=30,sc=.95,size=11)
settle("gate",lm_gate,2540,748,34,r=34,sc=.85,size=11)
# suburbs
for sx,sy,sn in [(1010,990,4),(1560,700,4),(1000,540,4),(1620,1560,6),(2000,1650,6),(2570,890,6),(2820,790,6),(2150,480,3)]:
    cluster(sx,sy,sn,52,22,seed=sx,mind=18)

# mountains: a few on island 4 only
random.seed(5)
for cx,cy,n,sp in [(2090,560,4,110),(2250,420,5,130),(2520,320,5,130),(2900,790,4,100)]:
    massif(cx,cy,n,sp,45,95,100,170)
mfoot_all=mfoot

# forests: heavy on the wild first island, groves on the second, parks in the towns
FOR=[("bib_wood",470,1385,150,50),("w1",250,1440,90,55),("w3",230,1620,55,28),("w4",700,1370,70,26),("w5",330,1360,60,28),("w6",700,1650,60,22),
     ("f1",760,640,120,60),("f2",900,530,90,40),("f3",1480,520,60,30),("f4",1020,950,70,25),("m1",1320,960,50,22),("m2",1580,640,40,22),
     ("l1",1580,1560,50,22),("l2",2100,1300,70,22),("l3",1900,1650,60,22),
     ("g1",2060,700,70,40),("g2",2200,560,60,35),("g3",2700,300,70,35),("g4",2950,720,60,40),("g5",2450,480,70,35),("g6",2100,880,50,25)]
for nm,cx,cy,rx,ry in FOR: excl.append((cx,cy,0))
def lbl_samples(P):
    d,ds=spl(P,False,12); return ds
LAB=[
 ([(340,1372),(470,1352),(600,1376)],"bib_wood",15,8),
 ([(950,1580),(1150,1560),(1350,1590)],"sea",26,12),
 ([(2520,1560),(2740,1540),(2940,1565)],"sea2",26,12),
 ([(160,260),(420,240),(680,265)],"sea",26,12),
 ([(2830,538),(2930,526),(3030,542)],"summit",14,8),
 ([(180,1250),(430,1232),(700,1248)],"isle1",17,9),
 ([(700,350),(1000,330),(1300,352)],"isle2",17,9),
 ([(1600,1840),(1850,1855),(2100,1840)],"isle3",17,9),
 ([(2100,170),(2500,150),(2900,172)],"isle4",17,9),
]
for P,t,sz,sp in LAB: addlabel(P,t,sz,sp); lblpts+=lbl_samples(P)
for nm,cx,cy,rx,ry in FOR: forest(cx,cy,rx,ry,seed=len(nm)*7+int(cx)%11)
for fx,fy,a,b,n in [(520,1650,46,26,6),(680,1625,50,26,6),(800,975,56,32,7),(1080,965,56,30,7),(1000,720,50,30,6),(1420,900,50,28,6),(1560,1480,50,28,6),(2130,1650,50,28,6)]:
    if not blocked(fx,fy,16,10,4): field(fx,fy,a,b,n)
# hills + rocks + stipple (fewer where the land is built over)
SKIP=[0.0,0.15,0.55,0.25]
random.seed(9)
for i in range(1700):
    x=random.uniform(100,3100); y=random.uniform(200,1780); w=random.uniform(18,38); h=random.uniform(8,16)
    k=isle_of(x,y)
    if k<0 or random.random()<SKIP[k]: continue
    if blocked(x,y,w*.8,14,10) or blocked(x,y-h,w*.8,14,10) or nearcoast(x,y,24) or lblblock(x,y): continue
    if any(math.hypot(x-a,y-b)<c for a,b,c in mfoot): continue
    hill(x,y,w,h)
random.seed(14)
for i in range(1100):
    x=random.uniform(100,3100); y=random.uniform(200,1780)
    k=isle_of(x,y)
    if k<0 or random.random()<SKIP[k]+.2: continue
    if blocked(x,y,6,10,6) or nearcoast(x,y,16) or lblblock(x,y): continue
    if any(math.hypot(x-a,y-b)<c for a,b,c in mfoot): continue
    objs.append((y,rock(x,y,random.uniform(3,5.5))))
random.seed(31)
tuft=[];dots=[]
for i in range(9000):
    x=random.uniform(100,3100); y=random.uniform(200,1780)
    k=isle_of(x,y)
    if k<0 or random.random()<SKIP[k]: continue
    if blocked(x,y,0,8,5) or nearcoast(x,y,12) or lblblock(x,y): continue
    if any(math.hypot(x-a,y-b)<c for a,b,c in mfoot): continue
    if any(math.hypot(x-a,y-b)<r for a,b,r in excl): continue
    if i%3==0: tuft.append(f"M{f(x)} {f(y)} l-2.4 -4 M{f(x)} {f(y)} l0 -5 M{f(x)} {f(y)} l2.4 -4")
    else: dots.append(f"M{f(x)} {f(y)} l.1 0")
stip=f'<path d="{" ".join(dots)}" class="dt"/><path d="{" ".join(tuft)}" class="nl"/>'

# ---------------- assemble landmarks, sort
objs.sort(key=lambda o:o[0])
body="".join(o[1] for o in objs)

# ---------------- sea: ripples round every island
def offset_ripples(dp,is_inside,ds,dashes):
    out=""
    n=len(dp)
    for (d,dash,op,sw) in zip(ds,dashes,[.75,.6,.45,.32,.22],[1,.9,.8,.7,.6]):
        A=[]
        for i,p in enumerate(dp):
            a=dp[(i-1)%n]; b=dp[(i+1)%n]
            dx,dy=b[0]-a[0],b[1]-a[1]; m=math.hypot(dx,dy) or 1
            nx,ny=-dy/m,dx/m
            q=(p[0]+nx*d,p[1]+ny*d)
            if is_inside((p[0]+nx*3,p[1]+ny*3)): q=(p[0]-nx*d,p[1]-ny*d)
            A.append((q[0]+math.sin(i*.9)*.8,q[1]))
        out+=f'<path d="{pl(A)} Z" class="rp" style="stroke-opacity:{op};stroke-width:{sw}" stroke-dasharray="{dash}"/>'
    return out
ripples=""
for d_,ds_ in ISL:
    ripples+=f'<path d="{d_}" class="ln2" style="fill:none"/>'
    ripples+=offset_ripples(ds_,lambda p,ds_=ds_:inside(p,ds_),[6,12,19,28,40],["70 6","40 9 90 12","55 14 30 10","30 18 70 22","20 30 40 36"])
for (d_,dp) in isl:
    ripples+=f'<path d="{d_}" class="ln2" style="fill:none"/>'
    ripples+=offset_ripples(dp,lambda p,dp=dp:inside(p,dp),[5,11,18],["50 6","30 9 60 11","25 14 40 16"])
# islet contents: a hill and a few trees
n_isl=len(objs)
random.seed(41)
for k,(ix,iy,rx,ry) in enumerate(ISLETS):
    hill(ix-4,iy+2,rx*.55,10)
    for i in range(8):
        x=random.uniform(ix-rx*.8,ix+rx*.8); y=random.uniform(iy-ry*.7,iy+ry*.7)
        if inside((x,y),isl[k][1]): objs.append((y,tree(x,y,11)))
sea_extra="".join(o[1] for o in sorted(objs[n_isl:],key=lambda o:o[0]))
# waves
waves=""
random.seed(3)
for i in range(650):
    x=random.uniform(40,3160); y=random.uniform(40,1960)
    if onland((x,y)): continue
    if any(inside((x,y),pp[1]) or min(math.hypot(x-a,y-b) for a,b in pp[1][::3])<28 for pp in isl): continue
    if min(math.hypot(x-a,y-b) for a,b in cd[::3])<56: continue
    waves+=f'<path d="M{f(x)} {f(y)} q{f(4)} {f(-4)} {f(8)} 0 t{f(8)} 0 t{f(8)} 0" class="wv"/>'
# ship
def ship(sx,sy,k=1):
    return (f'<g transform="translate({sx} {sy}) scale({k})"><path d="M-26 0 Q0 14 30 -2 L24 -8 L-20 -8 Z" class="ln" style="fill:var(--surf)"/><path d="M0 -8 L0 -52 M0 -50 L20 -12 L0 -12 M-1 -44 L-16 -14 L-1 -14" class="ln" style="fill:var(--surf)"/><path d="M0 -52 l9 3 l-9 3" class="ln"/><path d="M-40 8 q5 -4 10 0 t10 0 M20 10 q5 -4 10 0 t10 0" class="wv"/></g>')
def monster(x,y):
    return (f'<g transform="translate({x} {y})"><path d="M-60 6 q10 -26 22 -2 q10 -26 22 -2 q10 -24 22 0 q8 -14 20 -22 q6 -10 16 -8 q4 6 -2 10 q-8 2 -10 10" class="ln" style="fill:none"/><path d="M-60 6 q-8 4 -16 -2 M-60 6 q-6 8 -14 6" class="ln"/><circle cx="34" cy="-22" r="1.4" class="ln"/><path d="M-70 14 q6 -4 12 0 t12 0 t12 0 t12 0 t12 0 t12 0 t12 0" class="wv"/></g>')
def fish(x,y):
    return f'<g transform="translate({x} {y})"><path d="M0 0 q12 -9 26 0 q-14 9 -26 0 M26 0 l9 -6 l0 12 Z" class="ln" style="fill:var(--surf)"/><circle cx="6" cy="-1" r="1" class="ln"/></g>'
def lighthouse(x,y):
    s=f'<path d="M{x-26} {y+4} l8 -10 l10 4 l8 -8 l12 6 l10 -4 l6 12 Z" class="ln" style="fill:var(--surf)"/><path d="M{x-4} {y} l-3 -50 l14 0 l-3 50 Z" class="ln" style="fill:var(--surf)"/><path d="M{x} {y-46} l-2 0 M{x-3} {y-34} l9 0 M{x-5} {y-20} l11 0" class="nl"/>'
    s+=f'<path d="M{x-8} {y-50} l16 0 l-2 -8 l-12 0 Z M{x-6} {y-58} l6 -9 l6 9" class="ln" style="fill:var(--surf)"/><path d="M{x+10} {y-55} l22 -6 M{x+10} {y-53} l24 2 M{x-10} {y-55} l-22 -6 M{x-10} {y-53} l-24 2" class="nl" stroke-dasharray="3 3"/>'
    return s
LIGHTS=[(905,1425),(1640,795),(2492,1452),(2300,1062),(1585,1330),(760,1000)]
lights="".join(lighthouse(x,y) for x,y in LIGHTS)
SHIPS=[(1150,1420,1),(1300,1180,.7),(1650,960,.8),(2560,1250,.8),(2300,1130,.7),(1250,1900,.8),(300,1000,.7),(2750,1560,.7)]
sea="".join([monster(900,1800),monster(2650,1880),fish(1050,1330),fish(2540,1100),fish(1700,1150),fish(300,1850),fish(2900,1950),fish(450,500),fish(1900,200),fish(3050,1400),lights])
rocks_sea="".join(rock(x,y,6) for x,y in [(1000,1250),(1100,1650),(1750,1100),(2500,1650),(2650,1200),(450,1000),(480,990),(2900,1850),(1450,250),(200,600),(2000,1950),(1200,1500)])

# compass
cx,cy=2960,1790
def star(cx,cy,R,r,rot=0):
    s=""
    for k in range(4):
        ang=math.radians(-90+k*90+rot)
        tip=(cx+R*math.cos(ang),cy+R*math.sin(ang))
        l=(cx+r*math.cos(ang-math.pi/4),cy+r*math.sin(ang-math.pi/4)); rr=(cx+r*math.cos(ang+math.pi/4),cy+r*math.sin(ang+math.pi/4))
        s+=poly([(cx,cy),l,tip],"ln","var(--surf)")+poly([(cx,cy),rr,tip],"nl","url(#hA)")+poly([(cx,cy),rr,tip],"ln","none")
    return s
def label(x,y,t,size=17,anchor="middle",cls="lab",key=""):
    k=f' data-jl="{key}"' if key else ""
    return f'<text x="{f(x)}" y="{f(y)}" text-anchor="{anchor}" class="{cls}"{k} style="--fs:{size}">{t}</text>'
compass=f'<circle cx="{cx}" cy="{cy}" r="52" class="ln" fill="none"/><circle cx="{cx}" cy="{cy}" r="46" class="nl" fill="none" stroke-dasharray="2 3"/>'
compass+=star(cx,cy,44,11,45)+star(cx,cy,62,11,0)+f'<circle cx="{cx}" cy="{cy}" r="3.5" class="ln" style="fill:var(--surf)"/>'
compass+=label(cx,cy-70,"",17,key="n")+label(cx+80,cy+5,"",15,key="e")+label(cx-80,cy+5,"",15,key="w")+label(cx,cy+88,"",15,key="s")
# river + bridge
def offs(P,w0,w1):
    A=[];B=[]; n=len(P)
    for i,p in enumerate(P):
        a=P[max(i-1,0)]; b=P[min(i+1,n-1)]
        dx,dy=b[0]-a[0],b[1]-a[1]; m=math.hypot(dx,dy) or 1
        nx,ny=-dy/m,dx/m; w=w0+(w1-w0)*i/(n-1)+math.sin(i*.7)*.8
        A.append((p[0]+nx*w,p[1]+ny*w)); B.append((p[0]-nx*w,p[1]-ny*w))
    return A,B
river="";bridge=""
for ri,rd_ in enumerate(rdense_l):
    RS=rd_[::3]
    A,B=offs(RS,4,13)
    river+=f'<path d="{pl(A)}" class="ln"/><path d="{pl(B)}" class="ln"/>'
    A2,B2=offs(RS,1.5,6)
    river+=f'<path d="{pl(A2)}" class="wv" stroke-dasharray="10 8 3 9"/><path d="{pl(B2)}" class="wv" stroke-dasharray="5 10 14 7"/>'
    bi=min(range(6,len(dense)-6),key=lambda i:min(math.hypot(dense[i][0]-q[0],dense[i][1]-q[1]) for q in rd_[::2]))
    bp=dense[bi]; a_=dense[bi-6]; b_=dense[bi+6]; dx,dy=b_[0]-a_[0],b_[1]-a_[1]; m=math.hypot(dx,dy); tx,ty=dx/m,dy/m; nx,ny=-ty,tx
    hl=28 if ri==0 else 40; hw=8 if ri==0 else 11
    def P(u,v,bp=bp,tx=tx,ty=ty,nx=nx,ny=ny): return (bp[0]+tx*u+nx*v, bp[1]+ty*u+ny*v)
    bridge+=poly([P(-hl,-hw),P(hl,-hw),P(hl,hw),P(-hl,hw)],"ln","var(--surf)")
    bridge+=f'<path d="M{f(P(-hl,-hw)[0])} {f(P(-hl,-hw)[1])} Q{f(P(0,-hw)[0])} {f(P(0,-hw)[1]-10)} {f(P(hl,-hw)[0])} {f(P(hl,-hw)[1])} M{f(P(-hl,hw)[0])} {f(P(-hl,hw)[1])} Q{f(P(0,hw)[0])} {f(P(0,hw)[1]-10)} {f(P(hl,hw)[0])} {f(P(hl,hw)[1])}" class="ln"/>'
    for u in range(-hl+6,hl,7): bridge+=f'<path d="M{f(P(u,-hw)[0])} {f(P(u,-hw)[1])} L{f(P(u,hw)[0])} {f(P(u,hw)[1])}" class="nl"/>'
    if ri==1:
        for u in (-hl*.55,0,hl*.55): bridge+=f'<path d="M{f(P(u,hw)[0])} {f(P(u,hw)[1])} l0 {f(10)}" class="ln"/>'


# ---------------- labels svg  (texts come from ui/i18n.js: jr.l_<key>; "up" = shown in capitals)
lab_defs="";lab_svg=""
for i,(P_,t,sz,sp,op) in enumerate(LABELS):
    # the curve runs on beyond the visible text on both sides, so that the label can grow when the map is zoomed out
    PE=[(P_[0][0]+(P_[0][0]-P_[1][0])*1.1,P_[0][1]+(P_[0][1]-P_[1][1])*1.1)]+P_+[(P_[-1][0]+(P_[-1][0]-P_[-2][0])*1.1,P_[-1][1]+(P_[-1][1]-P_[-2][1])*1.1)]
    d,_=spl(PE,False,6)
    lab_defs+=f'<path id="lp{i}" d="{d}"/>'
    lab_svg+=f'<text class="cap" style="--fs:{sz};--ls:{sp}"><textPath href="#lp{i}" startOffset="50%" text-anchor="middle" data-jl="{t}" data-up="1"></textPath></text>'
for name,x,y,sz in PLACED:
    lab_svg+=f'<text x="{f(x)}" y="{f(y)}" text-anchor="middle" class="cap sm" data-jl="{name}" data-up="1" style="--fs:{sz};--ls:2"></text>'

isle_boxes="|".join(",".join(str(int(v)) for v in (min(p[0] for p in ds_),min(p[1] for p in ds_),max(p[0] for p in ds_),max(p[1] for p in ds_))) for ds_ in LANDS)
# ---- ambient motion: a few elements moved by CSS only (kept outside the wobble filter, so nothing is re-filtered)
amb=""
for i,(x,y,k) in enumerate(SHIPS):
    amb+=f'<g transform="translate({x} {y})"><g class="amb-ship" style="--i:{i}">{ship(0,0,k)}</g></g>'
random.seed(77)
for i in range(70):
    x=random.uniform(60,3140); y=random.uniform(60,1940)
    if onland((x,y)) or min(math.hypot(x-a,y-b) for a,b in cd[::3])<60: continue
    amb+=f'<g transform="translate({f(x)} {f(y)})"><path class="wv amb-wave" style="--i:{i}" d="M0 0 q4 -4 8 0 t8 0 t8 0"/></g>'
for i,(x,y) in enumerate([(500,380),(1500,300),(2300,160),(2900,1250),(1000,1950),(300,1150),(2000,1900),(2600,700)]):
    amb+=f'<g transform="translate({x} {y})"><g class="amb-bird" style="--i:{i}"><path class="nl" d="M-7 0 q3.5 -5 7 0 q3.5 -5 7 0"/></g></g>'
for i,(x,y) in enumerate([(1390,686),(1326,612),(2326,1522)]):
    amb+=f'<g transform="translate({x} {y})"><g class="amb-smoke" style="--i:{i}"><path class="nl" d="M0 0 c-6 -8 8 -14 0 -24 c-6 -8 8 -14 2 -24"/></g></g>'
for i,(x,y) in enumerate(LIGHTS):
    amb+=f'<g transform="translate({x} {y-56})"><path class="nl amb-beam" style="--i:{i}" d="M-48 0 L48 0"/></g>'
wpd=",".join(f"{d/L:.5f}" for d in WPD)
svg=f'''<svg id="jr-svg" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" data-w="{W}" data-h="{H}" data-isles="{isle_boxes}" aria-hidden="true">
<defs>
<pattern id="hA" width="3.2" height="3.2" patternUnits="userSpaceOnUse" patternTransform="rotate(50)"><line x1="0" y1="0" x2="0" y2="3.2" class="hl"/></pattern>
<pattern id="hB" width="2.4" height="2.4" patternUnits="userSpaceOnUse" patternTransform="rotate(-30)"><line x1="0" y1="0" x2="0" y2="2.4" class="hl"/></pattern>
<filter id="wob" filterUnits="userSpaceOnUse" x="0" y="0" width="{W}" height="{H}"><feTurbulence type="fractalNoise" baseFrequency="0.03" numOctaves="2" seed="4" result="n"/><feDisplacementMap in="SourceGraphic" in2="n" scale="2.4" xChannelSelector="R" yChannelSelector="G"/></filter>
{lab_defs}
</defs>
<g filter="url(#wob)">
<g id="sea">{ripples}{waves}{rocks_sea}{sea}</g>
<g id="tracks">{roads_svg}{"".join(f'<path d="{d}" class="trk"/>' for d in tpaths)}</g>
<g id="land">{stip}{river}{bridge}{body}</g>
<g id="isl">{sea_extra}</g>
<g>{compass}</g>
<g id="lbl">{lab_svg}</g>
<g id="lane">{lane}</g>
<g id="jr-route-g"><path id="jr-route" d="{dpath}" class="rt" data-wp="{wpd}"/></g>
</g>
<g id="amb">{amb}</g>
<g id="jr-dyn"></g>
</svg>'''
svg=re.sub(r' fill="([^"]+)"',lambda m:' style="fill:'+m.group(1)+'"',svg)
os.makedirs(os.path.dirname(OUT),exist_ok=True)
open(OUT,"w",encoding="utf8",newline="").write(svg)
print("ok",len(svg),"bytes; trees",sum(1 for o in objs if 'class="tr"' in o[1]))
