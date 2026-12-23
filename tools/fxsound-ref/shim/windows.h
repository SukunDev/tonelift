#pragma once
#include <stdint.h>
#include <wchar.h>
#include <string.h>
#include <stdlib.h>
typedef int BOOL; typedef unsigned long DWORD; typedef void* HANDLE; typedef void* HWND; typedef void* HKEY;
typedef long LONG; typedef unsigned int UINT; typedef wchar_t WCHAR; typedef char CHAR; typedef unsigned char BYTE;
typedef const wchar_t* LPCWSTR; typedef wchar_t* LPWSTR; typedef const char* LPCSTR; typedef char* LPSTR; typedef void* LPVOID;
typedef DWORD* LPDWORD; typedef unsigned short WORD; typedef long long LONGLONG; typedef void* HINSTANCE; typedef void* HMODULE;
#ifndef TRUE
#define TRUE 1
#define FALSE 0
#endif
#define WINAPI
#define __stdcall
#define __cdecl
#define _declspec(x)
#define __declspec(x)
#define MAX_PATH 260
#define MB_OK 0
#define MB_ICONERROR 0
#define MB_ICONWARNING 0
#define MB_ICONEXCLAMATION 0
#define MB_TOPMOST 0
#ifdef __cplusplus
extern "C" {
#endif
static inline int MessageBoxA(HWND h, LPCSTR a, LPCSTR b, UINT c){(void)h;(void)a;(void)b;(void)c;return 0;}
static inline int MessageBoxW(HWND h, LPCWSTR a, LPCWSTR b, UINT c){(void)h;(void)a;(void)b;(void)c;return 0;}
#ifdef __cplusplus
}
#endif
#define MessageBox MessageBoxW
typedef uintptr_t WPARAM; typedef intptr_t LPARAM; typedef intptr_t LRESULT; typedef float FLOAT;
typedef unsigned long ULONG; typedef short SHORT; typedef unsigned short USHORT; typedef int INT;
typedef long HRESULT; typedef DWORD REGSAM; typedef HKEY* PHKEY; typedef const void* LPCVOID; typedef BYTE* LPBYTE;
typedef unsigned long long ULONGLONG; typedef void VOID;
#define _wtoi(s) ((int)wcstol((s), NULL, 10))
#define _wtof(s) (wcstod((s), NULL))
#define _wtol(s) (wcstol((s), NULL, 10))
#ifdef __cplusplus
#include <cstdarg>
#include <cwchar>
/* MSVC's legacy swprintf without a size argument, with MSVC's meaning of %s (wide). */
int shim_vswprintf_msvc(wchar_t* buf, size_t n, const wchar_t* fmt, va_list ap);
inline int shim_swprintf(wchar_t* buf, const wchar_t* fmt, ...) {
  va_list ap; va_start(ap, fmt); int r = shim_vswprintf_msvc(buf, 4096, fmt, ap); va_end(ap); return r; }
inline int shim_swprintf(wchar_t* buf, size_t n, const wchar_t* fmt, ...) {
  va_list ap; va_start(ap, fmt); int r = shim_vswprintf_msvc(buf, n, fmt, ap); va_end(ap); return r; }
inline int shim_vswprintf(wchar_t* buf, size_t n, const wchar_t* fmt, va_list ap) { return shim_vswprintf_msvc(buf, n, fmt, ap); }
#define swprintf shim_swprintf
#define vswprintf shim_vswprintf
#endif
typedef struct { DWORD dwLowDateTime; DWORD dwHighDateTime; } FILETIME;
typedef struct { DWORD nLength; void* lpSecurityDescriptor; BOOL bInheritHandle; } SECURITY_ATTRIBUTES, *LPSECURITY_ATTRIBUTES;
typedef wchar_t TCHAR; typedef const wchar_t* LPCTSTR; typedef wchar_t* LPTSTR;
typedef uintptr_t DWORD_PTR; typedef intptr_t LONG_PTR; typedef uintptr_t ULONG_PTR; typedef uintptr_t SIZE_T;
#define _T(x) L##x
#define TEXT(x) L##x
#define FreeLibrary(h) (1)
#define _stricmp strcasecmp
#define _wcsicmp wcscasecmp
#define LOWORD(l) ((WORD)((DWORD_PTR)(l) & 0xffff))
#define HIWORD(l) ((WORD)((DWORD_PTR)(l) >> 16))
#include <stdio.h>
#include <strings.h>
#ifdef __cplusplus
extern "C" {
#endif
int _wfopen_s(FILE** f, const wchar_t* name, const wchar_t* mode);
#ifdef __cplusplus
}
#endif
typedef union { struct { DWORD LowPart; LONG HighPart; } u; long long QuadPart; } LARGE_INTEGER;
#ifdef __cplusplus
extern "C" {
#endif
BOOL QueryPerformanceCounter(LARGE_INTEGER* c);
BOOL QueryPerformanceFrequency(LARGE_INTEGER* f);
DWORD GetTickCount(void);
#ifdef __cplusplus
}
struct IMMDevice; struct IMMDeviceEnumerator;
#endif
