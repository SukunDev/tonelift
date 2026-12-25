#!/usr/bin/env python3
# Makes site/waves.bin, the waves at the top of the website: the loudness of 12 frequency bands,
# 30 times a second, in both recordings (12 rows of original.mp3, then 12 of tonelift.mp3; one
# scale per band for the two). Needs numpy, and the recordings as raw samples:
#
#   for n in original tonelift; do
#       ffmpeg -i site/audio/$n.mp3 -ac 1 -ar 32000 -f f32le /tmp/$n.f32
#   done
#   tools/site-waves.py /tmp site/waves.bin
import numpy as np,sys
S=sys.argv[1]; R=32000; FPS=30; B=12; N=2048
edges=np.geomspace(40,12000,B+1)
def bands(n):
    x=np.fromfile(f'{S}/{n}.f32',np.float32)[:24*R]; x=np.pad(x,(N//2,N)); w=np.hanning(N)
    fr=np.stack([np.abs(np.fft.rfft(x[i*R//FPS:i*R//FPS+N]*w))**2 for i in range(24*FPS)])
    f=np.fft.rfftfreq(N,1/R); out=[]
    for lo,hi in zip(edges,edges[1:]):
        m=(f>=lo)&(f<hi)
        if not m.any(): m[np.argmin(abs(f-(lo*hi)**.5))]=True
        out.append(np.sqrt(fr[:,m].sum(1)))
    a=np.stack(out); k=np.array([.25,.5,.25]); 
    return np.stack([np.convolve(np.r_[r[-1],r,r[0]],k,'valid') for r in a])
o,t=bands('original'),bands('tonelift'); top=np.maximum(t.max(axis=1),1e-9)[:,None]
q=lambda a:np.clip(a/top*255,0,255).round().astype(np.uint8)
(np.concatenate([q(o),q(t)])).tofile(sys.argv[2])
