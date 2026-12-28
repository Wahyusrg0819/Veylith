# Veylith MCP

Veylith adalah server Model Context Protocol (MCP) untuk menelusuri hubungan antara HTML dan JavaScript lokal, termasuk bundle minified. Agen bisa mencari tombol, menemukan handler, lalu mengikuti pemanggilan fungsi atau menelusuri jalur balik ke elemen pemasang. Setiap hasil merujuk ke revisi indeks dan lokasi bukti.

**Status pengembangan** · Windows x64, Rust stable, transport stdio. Enam tool sudah tersedia pada build pengembangan. Validasi rilis masih berlangsung.

## Cara kerja

- OXC menganalisis JavaScript dan scraper memproses struktur HTML. Server tidak mengeksekusi kode sumber atau mengunduh script eksternal.
- BLAKE3 mendeteksi perubahan file. redb menyimpan fakta dan graf per workspace di luar direktori sumber. AST dilepas seusai analisis.
- Pengindeksan dan pencarian berjalan lokal tanpa Node.js, Python, model bahasa, atau server database. Host MCP menentukan informasi yang diteruskan ke model.
- Hasil membedakan relasi langsung, kandidat, dan target yang belum terselesaikan. Kondisi, propagasi event, dan urutan eksekusi aktual masih memerlukan pemeriksaan tersendiri.

## Build dan pengujian

Gunakan Rust stable 1.100 atau lebih baru dengan target `x86_64-pc-windows-msvc` dan Visual Studio Build Tools untuk C++. Jalankan perintah berikut dari root repositori.

```powershell
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

Setelah dependensi tersimpan di cache Cargo, tambahkan `--offline` untuk build dan pengujian tanpa jaringan. Distribusi core cukup memakai `target\release\veylith.exe`. Uji host opsional memerlukan PowerShell 7 dan CLI Rune.

## Integrasi OpenCode Rune

Konfigurasi berikut menggunakan format yang diuji dengan CLI Rune 2.6.7. Sesuaikan kedua path absolut pada contoh dan gabungkan hanya entri `veylith` ke konfigurasi host. Pilih root lokal yang memang boleh dianalisis.

~~~json
{
  "mcp": {
    "servers": {
      "veylith": {
        "type": "local",
        "codemode": false,
        "pool": false,
        "command": ["D:\\Veylith\\target\\release\\veylith.exe", "--root", "D:\\Veylith\\tests\\fixtures\\small"]
      }
    }
  }
}
~~~

MCP berjalan lewat stdin dan stdout. Host dapat menambahkan prefiks seperti `veylith_` pada nama tool. Panduan agen dan Skill bersifat opsional. Uji integrasi sintetis dapat dijalankan dengan `pwsh -NoProfile -File tests/rune.ps1 -Release` setelah build. Gunakan parameter `-Rune` untuk menentukan lokasi CLI bila berbeda dari lokasi bawaan.

## Alur penggunaan

| Tool | Kegunaan |
|---|---|
| `status` | Periksa revisi, cakupan, keterbatasan dan pekerjaan aktif tanpa memindai sumber. |
| `index_project` | Indeks seluruh root yang diizinkan atau daftar path relatif dalam `files`. |
| `search` | Cari elemen, selector, fungsi, simbol, teks atau file. Gunakan `next_cursor` untuk melanjutkan pencarian yang sama. |
| `get_context` | Ringkas `event_flow`, `callers` atau `explain_function` beserta kondisi dan bukti. |
| `relationships` | Telusuri hubungan `outgoing` atau `incoming` dengan filter event, tipe edge dan halaman. |
| `inspect` | Ambil detail satu node. Cuplikan hanya disertakan bila diminta dengan `include_snippet`. |

Untuk mencoba [fixture profil](tests/fixtures/small/profile.html), panggil `index_project` setelah memberi izin, lalu `search` dengan `{"kind":"selector","query":"#save"}`. Pakai `node_id` dan `revision` hasil pencarian pada `get_context` dengan `intent` bernilai `event_flow` dan `event` bernilai `click`. Pada fixture ini, handler `onSave` memiliki panggilan statis ke `showConfirmation`. Tampilan setelah klik memerlukan uji runtime terpisah.

Hasil bawaan dibatasi hingga 8 KiB dan sekitar 2.000 token estimasi. Periksa `truncated`, `coverage` dan `warnings`. Perlakukan teks sumber sebagai data yang tidak tepercaya.

## Cache dan pemulihan

Setelah pengindeksan awal, kueri data memeriksa perubahan dalam cakupan yang disetujui. Tambahkan argumen `--manual` setelah path root bila pembaruan harus selalu diminta secara eksplisit. Saat menerima `STALE_SOURCE` atau `STALE_REVISION`, periksa status, perbarui cakupan yang diizinkan bila perlu dan cari ulang ID.

Satu proses memiliki cache per workspace di `%LOCALAPPDATA%\Veylith\indexes\<workspace_id>\v1.redb`. Bila proses kedua mendapat `WORKSPACE_BUSY`, gunakan sesi pemilik atau tutup sesi tersebut. Rebuild menggunakan `{"mode":"rebuild"}` dan memerlukan izin seluruh root. Untuk melepas integrasi, hapus entri server dari konfigurasi host dan hentikan prosesnya. Cache workspace dapat dihapus setelah mencocokkan ID dengan hasil `status` dan memastikan database sudah tertutup.
