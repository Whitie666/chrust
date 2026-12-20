# Generates the Chrust icon (chrust.svg and PNG sizes). Needs: pip install cairosvg
import math, cairosvg
C=512
def gear(n=10, r_in=300, r_out=372, tooth=0.42, base=0.58):
    # path of gear outline: alternating root and tip arcs, teeth as trapezoids
    pts=[]
    step=2*math.pi/n
    for i in range(n):
        a=i*step - math.pi/2
        # tooth occupies fraction of step; tip narrower than base
        b0=a-step*base/2; b1=a+step*base/2
        t0=a-step*tooth/2; t1=a+step*tooth/2
        nxt=a+step-step*base/2
        pts.append(('L',r_in,b0)); pts.append(('L',r_out,t0)); pts.append(('A',r_out,t1)); pts.append(('L',r_in,b1)); pts.append(('A',r_in,nxt))
    d=""
    first=True
    for kind,r,ang in pts:
        x=C+r*math.cos(ang); y=C+r*math.sin(ang)
        if first: d+=f"M{x:.1f},{y:.1f} "; first=False; continue
        if kind=='L': d+=f"L{x:.1f},{y:.1f} "
        else: d+=f"A{r},{r} 0 0 1 {x:.1f},{y:.1f} "
    return d+"Z"
def arc(r,a0,a1):
    x0=C+r*math.cos(math.radians(a0)); y0=C+r*math.sin(math.radians(a0))
    x1=C+r*math.cos(math.radians(a1)); y1=C+r*math.sin(math.radians(a1))
    large=1 if (a1-a0)%360>180 else 0
    return f"M{x0:.1f},{y0:.1f} A{r},{r} 0 {large} 1 {x1:.1f},{y1:.1f}"
svg=f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#2e1f17"/><stop offset="1" stop-color="#0f0a08"/>
    </linearGradient>
    <radialGradient id="glow" cx="0.5" cy="0.5" r="0.5">
      <stop offset="0" stop-color="#ff7a1a" stop-opacity="0.35"/><stop offset="1" stop-color="#ff7a1a" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="rust" x1="0.15" y1="0.05" x2="0.85" y2="0.95">
      <stop offset="0" stop-color="#ffc06b"/><stop offset="0.45" stop-color="#f26b1d"/><stop offset="1" stop-color="#9c2f08"/>
    </linearGradient>
    <linearGradient id="core" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#2a1b13"/><stop offset="1" stop-color="#120b08"/>
    </linearGradient>
    <linearGradient id="chrome" x1="0" y1="0" x2="0.3" y2="1">
      <stop offset="0" stop-color="#ffffff"/><stop offset="0.55" stop-color="#ffe7cc"/><stop offset="1" stop-color="#ffb877"/>
    </linearGradient>
    <radialGradient id="spark" cx="0.5" cy="0.5" r="0.5">
      <stop offset="0" stop-color="#fff6e0"/><stop offset="0.35" stop-color="#ffb347"/><stop offset="1" stop-color="#ff6a00" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="1024" height="1024" rx="228" fill="url(#bg)"/>
  <circle cx="512" cy="512" r="470" fill="url(#glow)"/>
  <path d="{gear()}" fill="url(#rust)"/>
  <circle cx="512" cy="512" r="236" fill="url(#core)"/>
  <circle cx="512" cy="512" r="236" fill="none" stroke="#000" stroke-opacity="0.35" stroke-width="10"/>
  <path d="{arc(148, 42, 318)}" fill="none" stroke="url(#chrome)" stroke-width="74" stroke-linecap="round"/>
  <g stroke="#ffb066" stroke-linecap="round" fill="none">
    <path d="M598,512 L760,512" stroke-width="30" stroke-opacity="0.95"/>
    <path d="M636,452 L736,452" stroke-width="18" stroke-opacity="0.55"/>
    <path d="M636,572 L736,572" stroke-width="18" stroke-opacity="0.55"/>
  </g>
  <circle cx="598" cy="512" r="64" fill="url(#spark)"/>
  <circle cx="598" cy="512" r="20" fill="#fff8ec"/>
</svg>'''
open("chrust.svg","w").write(svg)
cairosvg.svg2png(url='chrust.svg', write_to='chrust-1024.png', output_width=1024, output_height=1024)
for s in (256,64,32,16):
    cairosvg.svg2png(url='chrust.svg', write_to=f'chrust-{s}.png', output_width=s, output_height=s)
# Then, with ImageMagick:
#   convert chrust-256.png chrust-128.png chrust-64.png chrust-48.png chrust-32.png chrust-16.png chrust.ico
#   convert chrust-128.png -depth 8 rgba:chrust-128.rgba
