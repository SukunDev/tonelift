# Rencana desain situs Tonelift, versi 2

Status: disetujui dan diterapkan (25 Desember 2026), kecuali hero.

**Hero diganti pada hari yang sama:** pergantian preset saat scroll dinilai membosankan. Penggantinya:
gelombang lagu yang sama mengalir dari kiri ke kanan melewati garis Tonelift. Di kiri redup (Original),
di kanan terangkat dan berwarna. Garis mengikuti mouse atau jari, dan ikut mengatur suara saat musik
diputar. Tinggi gelombang diukur dari kedua rekaman (`tools/site-waves.py`). Foto preset pindah ke
bagian tersendiri. Bagian "Momen gerak utama" dan "Tata letak" di bawah adalah versi lamanya.

- **Subjek:** aplikasi peningkat suara untuk Linux.
- **Audiens:** pengguna Linux biasa, belum tentu paham audio.
- **Tugas halaman:** membuat orang mendengar bedanya, lalu memasang.
- **Masalah versi 1:** halaman tentang suara, tetapi diam. Tidak ada gerak, foto, atau suara.

## Palet

| Nama | Hex | Alasan |
|---|---|---|
| Studio | `#1a1430` | Latar hero dan navbar: ungu malam, bertekstur kisi peredam ruang studio |
| Coral | `#ff8468` | Bass, dari spektrum di aplikasi |
| Amber | `#f6c65b` | Nada tengah |
| Hijau | `#7fd6ab` | Nada tengah atas, warna tombol ON di aplikasi |
| Biru | `#7dbcf5` | Treble |
| Putih | `#ffffff` | Teks di atas Studio |

Warna spektrum tetap dari versi 1. Yang berubah: hero menjadi gelap supaya foto dan spektrum menyala.

## Huruf

Familjen Grotesk (sudah terpasang) untuk semua teks. Monospace hanya untuk perintah terminal.
Skala: 17 / 21 / 28 / 44 / 84 px; di ponsel headline 44 px.

## Tata letak

Hero menempel di layar. Setiap scroll mengganti preset: foto, headline, slider, dan equalizer.

```
+--------------------------------------------------------------+
| Tonelift      Effects  Listen  Install  Questions   [Install] |  navbar menempel
+--------------------------------------------------------------+
| Better sound                          +------------------+    |
| for music                             |  foto headphone  |    |
|                                       |     (besar)      |    |
| [Install Tonelift]  View on GitHub    +------------------+    |
|                                   Clarity  ----|---- 3.9      |
| Music  Movies  Gaming  Voice      Bass     ------|-- 4.7      |
| ▂▅▇▆▃▂▅▇█▆▄▂▃▅▆▄▂▁▃▅▇▅▃▂▄▆▅▃▂▁▃▅▆▄▂  spektrum selebar layar   |
+--------------------------------------------------------------+
| pita berjalan: Clarity  Ambience  Surround Sound  Bass Boost  |
+--------------------------------------------------------------+
| Listen: pemutar musik  [ Original | Tonelift ]                |
+--------------------------------------------------------------+
| Lima efek, kartu berfoto | Install | Questions | Footer       |
```

Rata kiri. Di ponsel: foto di atas, lalu headline, lalu slider; semuanya muat satu layar.

## Navbar

- Menempel di atas: nama, Effects, Listen, Install, Questions, dan tombol Install.
- Tautan bagian yang sedang dibaca ditandai garis berwarna.
- Ponsel: tombol Menu, dibuka dan ditutup dengan animasi singkat. Target sentuh minimal 44 px.

## Momen gerak utama

**Pergantian preset di hero.** Slider dan equalizer bergerak ke angka asli dari `presets/*.fac`:

| Slide | Headline | Clarity | Ambience | Surround | Dynamic | Bass |
|---|---|---|---|---|---|---|
| Music | Better sound for music | 3,9 | 2,8 | 2,8 | 1,6 | 4,7 |
| Movies | Better sound for movies | 4,7 | 0 | 3,9 | 6,7 | 2,8 |
| Gaming | Better sound for games | 2,8 | 0 | 0 | 6,7 | 2,8 |
| Voice | Better sound for voices | 5,7 | 0 | 0 | 7,5 | 0 |

Memakai resep `scroll-pinned-hero`: satu gestur satu slide, sekitar 1,1 detik, scroll terkunci
selama animasi, yang lama keluar dulu baru yang baru masuk. Nama preset juga bisa diklik.

Gerak lain hanya pendukung: pita efek yang berjalan pelan (bisa dijeda) dan respons tombol.
Dengan *reduced motion*, isi berganti langsung tanpa animasi, pita berhenti, scroll tidak dikunci.

## Suara: Original atau Tonelift

Potongan musik sekitar 20 detik diproses mesin Tonelift asli (`tlift render`, preset Music).
Pengunjung menekan Play, lalu berpindah antara Original dan Tonelift tanpa musik terputus.
Spektrumnya mengikuti suara yang diputar. Tidak pernah berbunyi sendiri.

Musiknya harus berlisensi bebas (CC0). Beda kerasnya suara ditulis jujur, karena Tonelift
memang menaikkan volume.

## Foto

Lima sampai delapan foto stok berlisensi bebas: headphone, bioskop di rumah, gaming, podcast, speaker.
Sumber dicatat di `site/CREDITS.md`. Format WebP, sekitar 100 KB per foto.

## Lottie

Tidak dipakai. Spektrum dan slider sudah menjadi animasinya.

## Teknis

Tetap HTML, CSS, dan JavaScript biasa, tanpa Next.js: halamannya satu dan sudah terbit lewat
GitHub Action. Diuji di delapan ukuran layar dari daftar skill, termasuk ponsel menyamping.

## Yang diganti setelah ditinjau

- "Headline naik dan spektrum bergerak saat halaman dibuka" diganti pergantian preset: yang pertama
  cocok untuk produk audio apa pun, yang kedua memperlihatkan cara kerja Tonelift.
- Screenshot di hero dipindah ke bagian Install, sebagai gambaran layar yang akan dibuka.
- Latar hitam diganti ungu Studio, supaya tidak menjadi "hitam dengan satu aksen terang".
