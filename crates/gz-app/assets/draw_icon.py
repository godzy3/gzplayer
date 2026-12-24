"""gzplayer のアイコンを描く。assets で `python draw_icon.py` を実行すると gzplayer.ico と icon256.png を作り直す（Pillow が要る）。"""
from PIL import Image, ImageDraw, ImageFilter, ImageChops
N=1024
def lerp(a,b,t): return tuple(int(a[i]+(b[i]-a[i])*t) for i in range(len(a)))
def vgrad(w,h,top,bot):
    g=Image.new('RGBA',(1,h))
    for y in range(h): g.putpixel((0,y),lerp(top,bot,y/(h-1))+(255,))
    return g.resize((w,h))
def rr_mask(w,h,r,box=None):
    m=Image.new('L',(w,h),0); ImageDraw.Draw(m).rounded_rectangle(box or (0,0,w-1,h-1),r,fill=255); return m
def icon(small=False):
    im=Image.new('RGBA',(N,N),(0,0,0,0))
    m=36; body=(m,m,N-m,N-m); R=200
    # drop shadow
    sh=Image.new('RGBA',(N,N),(0,0,0,0)); ImageDraw.Draw(sh).rounded_rectangle((m,m+18,N-m,N-m+10),R,fill=(0,0,0,150))
    im.alpha_composite(sh.filter(ImageFilter.GaussianBlur(14)))
    # metal body
    w=N-2*m; metal=vgrad(w,w,(0x6A,0x6F,0x76),(0x22,0x24,0x28))
    d=ImageDraw.Draw(metal)
    if not small:
        for y in range(0,w,4):
            a=6+(y*17+y//3)%8
            d.line((0,y,w,y),fill=(255,255,255,a) if (y//4)%2 else (0,0,0,a))
    bm=rr_mask(w,w,R); im.paste(metal,(m,m),bm)
    d=ImageDraw.Draw(im)
    d.rounded_rectangle(body,R,outline=(255,255,255,70),width=6)
    d.rounded_rectangle((m+6,m+6,N-m-6,N-m-6),R-6,outline=(0,0,0,90),width=4)
    # LCD
    p=150 if not small else 120; lb=(p,p,N-p,N-p); lw=N-2*p; LR=90
    im.paste(Image.new('RGBA',(lw+24,lw+24),(0,0,0,200)),(p-12,p-12),rr_mask(lw+24,lw+24,LR+12))
    lcd=vgrad(lw,lw,(0x06,0x12,0x1A),(0x0F,0x33,0x46))
    ld=ImageDraw.Draw(lcd)
    # bars
    hs=[0.55,0.85,1.0,0.7,0.45] if not small else [0.55,0.9,1.0,0.65]
    n=len(hs); gap=lw*0.06; bw=(lw-gap*(n+1))/n; base=lw*0.86; top=lw*0.14
    glow=Image.new('RGBA',(lw,lw),(0,0,0,0)); gd=ImageDraw.Draw(glow)
    dim=Image.new('RGBA',(lw,lw),(0,0,0,0)); dd=ImageDraw.Draw(dim)
    segs=8 if not small else 0
    for i,h in enumerate(hs):
        x0=gap+i*(bw+gap); x1=x0+bw; y0=base-(base-top)*h
        if segs:
            sh_=(base-top)/segs
            for k in range(segs):
                ya=base-(k+1)*sh_+sh_*0.22; yb=base-k*sh_
                on = yb-1>y0
                col=lerp((0x3F,0x9F,0xC8),(0xB8,0xF2,0xFF),k/segs) if on else (0xA6,0xEB,0xFF)
                (gd if on else dd).rectangle((x0,ya,x1,yb),fill=col+((255,) if on else (18,)))
        else:
            gd.rounded_rectangle((x0,y0,x1,base),8,fill=(0x9A,0xE6,0xFF,255))
        # peak cap
        py=y0-(base-top)*0.10
        gd.rectangle((x0,py-lw*0.025,x1,py),fill=(0xD8,0xF8,0xFF,255))
    lcd.alpha_composite(dim)
    lcd.alpha_composite(glow.filter(ImageFilter.GaussianBlur(18)))
    lcd.alpha_composite(glow)
    gl=Image.new('RGBA',(lw,lw),(0,0,0,0)); ImageDraw.Draw(gl).rectangle((0,0,lw,lw//2),fill=(255,255,255,14)); lcd.alpha_composite(gl)
    im.paste(lcd,(p,p),rr_mask(lw,lw,LR))
    return im
big=icon(); small=icon(True)
sizes=[16,20,24,32,40,48,64,128,256]
imgs=[(small if s<=32 else big).resize((s,s),Image.LANCZOS) for s in sizes]
imgs[-1].save('gzplayer.ico',sizes=[(s,s) for s in sizes],append_images=imgs[:-1])
big.resize((256,256),Image.LANCZOS).save('icon256.png')
