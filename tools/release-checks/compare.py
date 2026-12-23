import struct, sys, math
def wav(p):
    b = open(p,'rb').read()
    # find 'fmt ' and 'data' chunks
    i = 12; ch = None; data = None
    while i < len(b):
        cid = b[i:i+4]; sz = struct.unpack('<I', b[i+4:i+8])[0]
        if cid == b'fmt ': ch = struct.unpack('<H', b[i+10:i+12])[0]
        if cid == b'data': data = b[i+8:i+8+sz]; break
        i += 8 + sz + (sz & 1)
    n = len(data)//4
    return ch, struct.unpack(f'<{n}f', data)
ch, off = wav(sys.argv[1]); ch2, rec = wav(sys.argv[2]); names = sys.argv[3].split(',')
assert ch == ch2, (ch, ch2)
def first(x, c):
    for i in range(c, len(x), ch):
        if abs(x[i]) > 1e-3: return i // ch
start_o, start_r = first(off, 0), first(rec, 0)
print(f"{ch} channels; alignment offline frame {start_o}, recording frame {start_r}")
frames = min(len(off)//ch - start_o, len(rec)//ch - start_r) - 100
worst = 0
for c in range(ch):
    d = [abs(off[(start_o+f)*ch+c] - rec[(start_r+f)*ch+c]) for f in range(frames)]
    e = math.sqrt(sum(rec[(start_r+f)*ch+c]**2 for f in range(frames))/frames)
    exact = sum(1 for v in d if v == 0.0)
    worst = max(worst, max(d))
    print(f"  {names[c]:>4}: rms {20*math.log10(max(e,1e-12)):6.1f} dBFS, max |realtime - offline| {max(d):.2e}, identical samples {100*exact/frames:5.1f}%")
print("PASS" if worst < 1e-5 else "FAIL")

