#!/bin/bash
# Builds FxSound's own C/C++ engine (dsp/ in github.com/fxsound2/fxsound-app) natively on
# Linux, with a small Win32 shim, as the reference the Rust port is tested against.
#
#   tools/fxsound-ref/build.sh <path-to-fxsound-app>      -> target/fxsound-ref/harness
#
# Needs clang and 32-bit glibc/libstdc++ (lib32-glibc, lib32-gcc-libs): the engine was
# written for Win32, where `long` is 32 bits, so it is built with -m32, and with SSE math
# (-msse2 -mfpmath=sse) so floats round like MSVC x64 rather than through x87.
set -euo pipefail

SRC=$(realpath "${1:?usage: build.sh <path-to-fxsound-app>}")
HERE=$(dirname "$(realpath "$0")")
ROOT=$(realpath "$HERE/../..")
OUT=$ROOT/target/fxsound-ref
ENG=$OUT/src
CI=$OUT/include

rm -rf "$ENG" "$CI"
mkdir -p "$ENG" "$CI" "$OUT/obj"
cp -r "$SRC/dsp" "$ENG/dsp"
cp -r "$SRC/audiopassthru/include" "$ENG/apinc"
cp -r "$SRC/audiopassthru/src" "$ENG/apsrc"

# Windows file names are case-insensitive. Give every header a lower-case alias, both in
# its own directory (so "x.h" resolves next to the including file first, as with MSVC)
# and in one global include directory, then lower-case every #include target.
find "$ENG" -type f \( -name '*.h' -o -name '*.H' \) | while read -r h; do
  d=$(dirname "$h"); b=$(basename "$h"); l=${b,,}
  [[ $b != "$l" && ! -e $d/$l ]] && ln -s "$b" "$d/$l"
done
# Global aliases, lowest priority first so later ones win, matching the project's
# include order: dsp/ptutil/include, dsp/include, then audiopassthru/include.
for dir in "$ENG/apsrc" "$ENG/apinc" "$ENG/dsp" "$ENG/dsp/include" "$ENG/dsp/ptutil/include"; do
  find "$dir" -type f \( -name '*.h' -o -name '*.H' \) | while read -r h; do b=$(basename "$h"); ln -sf "$h" "$CI/${b,,}"; done
done
for h in "$HERE"/shim/*.h; do b=$(basename "$h"); ln -sf "$h" "$CI/${b,,}"; done
find "$ENG" -type f \( -name '*.c' -o -name '*.cpp' -o -name '*.h' -o -name '*.H' \) -print0 |
  xargs -0 perl -pi -e 's{^(\s*#\s*include\s*[<"])([^>"]+)([>"])}{my($a,$p,$c)=($1,$2,$3); $p=~s{.*[\\/]}{}; "$a".lc($p)."$c"}e'

# The engine's own source list, minus WAV-file I/O (Windows mmio), plus the few
# audiopassthru utilities it links against. The rest of audiopassthru is in shim.cpp.
grep -o 'ClCompile Include="[^"]*"' "$SRC/dsp/DfxDsp.vcxproj" | sed 's/ClCompile Include=//; s/"//g; s|\\|/|g' |
  grep -v '^ptutil/PWAV/' > "$OUT/sources.txt"
(cd "$ENG/dsp" && for d in MTH SLOUT MRY; do ls ../apsrc/$d/*.cpp; done) >> "$OUT/sources.txt"

FLAGS=(-m32 -msse2 -mfpmath=sse -O2 -w -fms-extensions
       -DWIN32 -DNDEBUG -D_LIB -DPT_NON_MFC -DDSPSOFT_TARGET -DPT_DSP_BUILD=PT_DSP_DFX -I"$CI")
objs=()
cd "$ENG/dsp"
while read -r f; do
  lang=c++; [[ $f == *.c ]] && lang=c
  o=$OUT/obj/$(echo "$f" | tr '/.' '__').o
  clang -c -x $lang "${FLAGS[@]}" "$f" -o "$o" || { echo "failed: $f" >&2; exit 1; } &
  objs+=("$o")
  (( ${#objs[@]} % 16 == 0 )) && wait
done < "$OUT/sources.txt"
wait
for o in "${objs[@]}"; do [[ -f $o ]] || { echo "missing $o" >&2; exit 1; }; done
clang++ -c "${FLAGS[@]}" "$HERE/shim/shim.cpp" -o "$OUT/obj/shim.o"
clang++ -c "${FLAGS[@]}" -I"$ENG/dsp/include" "$HERE/harness.cpp" -o "$OUT/obj/harness.o"
clang++ -m32 "${objs[@]}" "$OUT/obj/shim.o" "$OUT/obj/harness.o" -o "$OUT/harness" -lm
echo "built $OUT/harness"
