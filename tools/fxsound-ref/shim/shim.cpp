// Linux stand-ins for the Win32 / audiopassthru functions FxSound's engine calls.
// Only what the DSP path needs; the "registry" is an in-memory map.
#include "windows.h"
#undef vswprintf
#undef swprintf
#include <map>
#include <string>
#include <cwctype>
#include <ctime>
#include <cstdio>
#include <cstdlib>

#define OKAY 0
#define NOT_OKAY 1
class CSlout;

int shim_vswprintf_msvc(wchar_t* buf, size_t n, const wchar_t* fmt, va_list ap) {
  // MSVC wide printf: %s / %c are wide, %S / %C are narrow. glibc is the reverse.
  std::wstring f;
  for (const wchar_t* p = fmt; *p; ++p) {
    f += *p;
    if (*p != L'%') continue;
    if (p[1] == L'%') { f += *++p; continue; }
    bool has_len = false;
    while (*++p && !wcschr(L"diouxXeEfFgGaAcspnSC", *p)) { if (*p == L'l' || *p == L'h') has_len = true; f += *p; }
    if (!*p) break;
    if ((*p == L's' || *p == L'c') && !has_len) { f += L'l'; f += *p; }
    else if (*p == L'S') f += L's';
    else if (*p == L'C') f += L'c';
    else f += *p;
  }
  return vswprintf(buf, n, f.c_str(), ap);
}

// ---- registry -----------------------------------------------------------------------
static std::map<std::wstring, std::wstring>& reg() { static std::map<std::wstring, std::wstring> m; return m; }
static std::wstring regkey(int cls, const wchar_t* name) {
  std::wstring k = std::to_wstring(cls) + L":";
  for (const wchar_t* p = name; *p; ++p) k += (wchar_t)towlower(*p);
  return k;
}
int regCreateKey_Wide(int cls, wchar_t* name, wchar_t* data) {
  if (!name || !data) return NOT_OKAY;
  reg()[regkey(cls, name)] = data;
  if (getenv("SHIM_REG_LOG")) fprintf(stderr, "W %ls = %ls\n", regkey(cls, name).c_str(), data);
  return OKAY;
}
int regReadKey_Wide(int cls, wchar_t* name, int* exists, wchar_t* data, unsigned long size) {
  *exists = 0;
  if (!name) return NOT_OKAY;
  auto it = reg().find(regkey(cls, name));
  if (getenv("SHIM_REG_LOG")) fprintf(stderr, "R %ls -> %ls\n", regkey(cls, name).c_str(), it == reg().end() ? L"(missing)" : it->second.c_str());
  if (it == reg().end()) return OKAY;
  wcsncpy(data, it->second.c_str(), size); if (size) data[size - 1] = 0;
  *exists = 1;
  return OKAY;
}

// ---- strings and files --------------------------------------------------------------
int pstrCalcLocationOfStrInStr_Wide(wchar_t* hay, wchar_t* needle, int start, int* loc, int* found) {
  if (!hay || !needle || start < 0) return NOT_OKAY;
  *found = 0; *loc = -1;
  wchar_t* w = wcsstr(hay + start, needle);
  if (w) { *loc = (int)(w - hay); *found = 1; }
  return OKAY;
}
static std::string narrow(const wchar_t* w) {
  std::string s; for (; w && *w; ++w) s += (*w < 128 ? (char)*w : '?');
  for (auto& c : s) if (c == '\\') c = '/';
  return s;
}
int pstrCovertWideCharStringToUTF8String_WithAlloc(wchar_t* w, char** out, int* len) {
  std::string s = narrow(w); *out = (char*)malloc(s.size() + 1); memcpy(*out, s.c_str(), s.size() + 1); *len = (int)s.size(); return OKAY;
}
int pstrCovertUTF8StringToWideCharString_WithAlloc(char* c, wchar_t** out, int* len) {
  size_t n = strlen(c); *out = (wchar_t*)malloc((n + 1) * sizeof(wchar_t));
  for (size_t i = 0; i <= n; i++) (*out)[i] = (unsigned char)c[i];
  *len = (int)n; return OKAY;
}
FILE* fileOpen_Wide(wchar_t* name, wchar_t* mode, CSlout*) { return fopen(narrow(name).c_str(), narrow(mode).c_str()); }
int fileExist_Wide(wchar_t* name, int* exists) { FILE* f = fopen(narrow(name).c_str(), "r"); *exists = f != nullptr; if (f) fclose(f); return OKAY; }
extern "C" int _wfopen_s(FILE** f, const wchar_t* name, const wchar_t* mode) { *f = fopen(narrow(name).c_str(), narrow(mode).c_str()); return *f ? 0 : 1; }

// ---- 24-bit packing (only used for 24-bit integer streams, which the tests do not use)
int pwav24BitToFloat(char* in, float* out, int n, int stereo) {
  int count = n * (stereo ? 2 : 1);
  for (int i = 0; i < count; i++) {
    int v = (unsigned char)in[3*i] | ((unsigned char)in[3*i+1] << 8) | ((signed char)in[3*i+2] << 16);
    out[i] = (float)v / 8388608.0f;
  }
  return OKAY;
}
int pwavFloatTo24Bit(float* in, char* out, int n, int stereo) {
  int count = n * (stereo ? 2 : 1);
  for (int i = 0; i < count; i++) {
    float x = in[i] > 1.0f ? 1.0f : (in[i] < -1.0f ? -1.0f : in[i]);
    int v = (int)(x * 8388607.0f);
    out[3*i] = v & 0xff; out[3*i+1] = (v >> 8) & 0xff; out[3*i+2] = (v >> 16) & 0xff;
  }
  return OKAY;
}

// ---- time and the obsolete DSP card -------------------------------------------------
extern "C" BOOL QueryPerformanceCounter(LARGE_INTEGER* c) { timespec t; clock_gettime(CLOCK_MONOTONIC, &t); c->QuadPart = t.tv_sec * 1000000000LL + t.tv_nsec; return 1; }
extern "C" BOOL QueryPerformanceFrequency(LARGE_INTEGER* f) { f->QuadPart = 1000000000LL; return 1; }
extern "C" DWORD GetTickCount(void) { timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return (DWORD)(t.tv_sec * 1000 + t.tv_nsec / 1000000); }
extern "C" int comHrdwrGetChar(void) { return 0; }
extern "C" int comHrdEepromWriteUlong(void) { return OKAY; }
extern "C" int comHrdEepromReadUlong(void) { return OKAY; }
int pstrConvertToWideCharString(char* in, wchar_t* out, int size) {
  int i = 0; for (; in[i] && i < size - 1; i++) out[i] = (unsigned char)in[i]; out[i] = 0; return OKAY;
}
int pstrConvertWideCharStringToAnsiCharString(wchar_t* in, char* out, int size) {
  int i = 0; for (; in[i] && i < size - 1; i++) out[i] = in[i] < 128 ? (char)in[i] : '?'; out[i] = 0; return OKAY;
}
