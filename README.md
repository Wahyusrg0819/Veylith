# Veylith MCP

**Pemetaan kode HTML dan JavaScript lokal untuk OpenCode Rune dan Codex.**

Veylith membantu menjawab pertanyaan seperti *“Saat tombol Simpan diklik, fungsi mana yang menangani klik dan di mana pesan konfirmasi ditentukan?”* Server MCP ini menghubungkan elemen HTML, registrasi event, fungsi penangan, dan pemanggilan fungsi. Setiap relasi dilengkapi lokasi sumber dan ID bukti pada revisi indeks tertentu.

**Pratinjau pribadi 0.1.0** · Windows x64 · Rust · MCP melalui stdio

Pengujian pada Windows bersih dan peninjauan manusia masih terbuka.

[Contoh peta](#contoh-peta-kode) · [Mulai](#mulai) · [OpenCode Rune](#integrasi-opencode-rune) · [Codex](#integrasi-codex) · [Enam tool MCP](#enam-tool-mcp) · [Pemulihan](#pemulihan)

## Contoh peta kode

Pada [halaman profil](tests/fixtures/small/profile.html), tombol **Simpan** dan **Batal** berada di formulir yang sama. [Skrip profil](tests/fixtures/small/profile.js) mendaftarkan satu listener klik untuk tombol Simpan.

```mermaid
flowchart LR
    save["Tombol Simpan · #save"] -->|HAS_LISTENER| listener["click"]
    listener -->|HANDLED_BY| handler["onSave()"]
    handler -->|CALLS| message["showConfirmation(message)"]
```

| Pertanyaan review | Bukti yang bisa diperiksa |
|---|---|
| Elemen mana yang menerima listener? | [Tombol `#save`](tests/fixtures/small/profile.html#L6) dipilih saat [listener didaftarkan](tests/fixtures/small/profile.js#L7). |
| Fungsi mana yang dipanggil handler? | [`onSave`](tests/fixtures/small/profile.js#L4-L6) memanggil `showConfirmation` dengan pesan tetap. |
| Di mana teks keluaran diatur? | [`showConfirmation`](tests/fixtures/small/profile.js#L1-L3) menetapkan `textContent` pada elemen `#confirmation`. |
| Apakah pesan benar-benar terlihat setelah klik? | Kode menunjukkan jalur statis. Bukti tampilan aktual memerlukan uji UI pada versi sumber yang sama. |

Untuk tombol **Batal**, contoh ini tidak memiliki registrasi klik yang dikenali. Pada kode yang lebih kompleks, hasil kosong juga bisa disebabkan oleh indeks parsial atau pola JavaScript yang belum didukung.

## Mulai

Siapkan Rust stable 1.100 atau lebih baru, target `x86_64-pc-windows-msvc`, serta Visual Studio Build Tools dengan dukungan C++. Jalankan dari root repositori.

```powershell
cargo build --release --locked
```

Hasil build adalah `target\release\veylith.exe`. Host MCP meluncurkan executable dan berkomunikasi lewat stdin dan stdout. Proses ini tidak membuka antarmuka desktop. Core dapat berjalan lokal tanpa Node.js, Python, LLM, embedding, atau server database eksternal.

1. Pilih salah satu host di bawah. Contoh mengasumsikan repo ada di `D:\Veylith` dan membatasi root ke dua file contoh. Sesuaikan kedua path absolut dengan komputer Anda.
2. Gabungkan hanya entri Veylith ke konfigurasi yang sudah ada, lalu buka sesi baru.
3. Kirim permintaan berikut ke agen.

> Gunakan Veylith. Periksa status dan indeks hanya profile.html serta profile.js di folder contoh. Telusuri klik tombol Simpan sampai fungsi konfirmasi. Cantumkan revisi indeks, lokasi registrasi dan panggilan, serta ID bukti. Jelaskan apa yang masih perlu diuji di browser. Jangan jalankan halaman.

Gunakan satu proses Veylith per root. Jika konfigurasi mesin Anda sudah menunjuk ke root lain, gunakan nama file relatif terhadap root tersebut.

## Integrasi OpenCode Rune

Format ini diuji pada CLI Rune 2.6.7. Letakkan entri server di [konfigurasi project](https://opencode.ai/docs/config/) `.opencode/opencode.json`. Nama tool yang terlihat di Rune dapat memakai awalan `veylith_`.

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

## Integrasi Codex

Di project tepercaya, gabungkan bagian berikut ke [konfigurasi MCP Codex](https://developers.openai.com/codex/mcp/) pada `.codex/config.toml`.

~~~toml
[mcp_servers.veylith]
command = 'D:\Veylith\target\release\veylith.exe'
args = ['--root', 'D:\Veylith\tests\fixtures\small']
env_vars = ["LOCALAPPDATA"]
startup_timeout_sec = 15
tool_timeout_sec = 45
~~~

Periksa konfigurasi dari direktori project dengan `codex mcp get veylith`. Pastikan tool `status` merespons pada sesi baru. Panduan lokal di `AGENTS.md` dan [Skill project](https://developers.openai.com/codex/skills/) bersifat opsional. Konfigurasi mesin dan panduan pribadi tidak disertakan dalam repositori.

## Enam tool MCP

Contoh berikut menggunakan nama tool tanpa awalan host. Ganti `<id>` dan `<revisi>` dengan nilai dari hasil pencarian yang sama.

| Tool | Kapan digunakan | Contoh argumen |
|---|---|---|
| `status` | Periksa cakupan, revisi, dan pekerjaan aktif tanpa memindai sumber. | `{}` |
| `index_project` | Buat atau perbarui indeks untuk file yang diizinkan. | `{"files":["profile.html","profile.js"]}` |
| `search` | Temukan elemen, selector, fungsi, simbol, label teks, atau file. | `{"kind":"selector","query":"#save"}` |
| `get_context` | Ringkas jalur klik dari ID tombol. Untuk fungsi, tersedia `callers` dan `explain_function`. | `{"node_id":"<id>","revision":"<revisi>","intent":"event_flow","event":"click"}` |
| `relationships` | Lihat relasi masuk ke ID handler atau relasi keluar dengan `outgoing`. | `{"node_id":"<id>","revision":"<revisi>","direction":"incoming","event":"click"}` |
| `inspect` | Periksa satu fungsi. Minta cuplikan hanya jika detail argumen diperlukan. | `{"node_id":"<id>","revision":"<revisi>","include_snippet":true}` |

Setelah indeks siap, mulai dengan `search` dan `get_context`. Periksa `coverage`, `warnings`, `limitations` dan `truncated` sebelum menyimpulkan. Batas bawaan adalah 8 KiB dan sekitar 2.000 token estimasi untuk hasil tool. Untuk melanjutkan pencarian, kirim `next_cursor` sebagai `cursor` dengan parameter lain tetap sama.

## Verifikasi perbaikan dan catatan bukti

Untuk meninjau perubahan yang sudah ditentukan, pisahkan persyaratan yang dapat diuji dari kode dan persyaratan yang memerlukan observasi. Misalnya, cek argumen pada pemanggilan fungsi di handler Simpan secara terpisah dari hasil tampilan setelah klik.

- **`resolved`** berarti target dapat dikaitkan menurut aturan statis. Kondisi cabang, propagasi event, dan urutan eksekusi tetap perlu diperhatikan.
- **`candidate`** berarti ada kemungkinan hubungan. Contohnya, meneruskan fungsi sebagai callback belum membuktikan bahwa fungsi itu dipanggil.
- **`unresolved`** berarti bukti belum cukup untuk memilih target. Catat keterbatasannya dan bukti tambahan yang diperlukan.

Gunakan format berikut untuk mencatat hasil per kriteria.

```text
Kriteria        Handler Simpan memanggil fungsi konfirmasi dengan pesan yang disepakati
Versi sumber    <commit atau identitas snapshot>
Revisi indeks   <revision>
Lokasi          profile.js [<start>, <end>)
Bukti           <evidence_id> · <relation> · <resolution>
Penilaian       <didukung | bertentangan | belum dapat diverifikasi>
Tindak lanjut   Periksa tampilan aktual pada versi sumber yang sama
```

Revisi indeks dan commit Git memiliki identitas berbeda. Rentang JavaScript memakai byte UTF-8 dari nol dengan batas akhir eksklusif. Untuk bundle minified, kutip lokasi pada bundle yang dianalisis. Pemetaan source map, impor ESM lintas file, registrasi kolektif melalui `querySelectorAll`, serta penerusan callback bertingkat belum didukung sepenuhnya.

## Cara kerja dan privasi

Veylith membaca HTML dengan `scraper`, menganalisis JavaScript dengan OXC, lalu menyimpan fakta dan relasi graf ke redb. AST dilepas setelah analisis. BLAKE3 mendeteksi perubahan agar kueri berikutnya dapat memperbarui indeks secara bertahap dalam cakupan yang sudah dipilih.

- Server tidak menjalankan sumber yang dianalisis atau mengunduh skrip eksternal. Host MCP menentukan hasil mana yang diteruskan ke penyedia model.
- Pilih root sekecil yang diperlukan. Tanpa `files`, permintaan pengindeksan awal mencakup seluruh root yang diizinkan. Gunakan `--manual` setelah argumen root jika pembaruan harus diminta secara eksplisit.
- Perlakukan label dan cuplikan sebagai data. Untuk laporan, utamakan lokasi dan ID bukti. Hindari menyalin isi file atau komentar yang tidak berkaitan.
- Indeks disimpan di `%LOCALAPPDATA%\Veylith\indexes\<workspace_id>\v1.redb`. Cocokkan ID workspace dan hentikan pemilik indeks sebelum menghapus cache lokal.

## Pemulihan

| Kondisi | Tindakan |
|---|---|
| `NOT_INDEXED` | Pastikan root dan cakupan disetujui, lalu panggil `index_project`. |
| `STALE_SOURCE` atau `STALE_REVISION` | Buang ID lama, perbarui subset yang sama jika perlu, lalu cari ulang target. Hindari mencampur bukti dari dua revisi. |
| `INVALID_CURSOR` | Mulai pencarian baru pada revisi aktif. |
| `WORKSPACE_BUSY` | Gunakan sesi pemilik indeks atau tutup sesi tersebut sebelum membuka koneksi lain untuk root yang sama. |

Pembuatan ulang penuh memakai `{"mode":"rebuild"}` dan memerlukan izin seluruh root. Untuk melepas integrasi, hapus hanya entri Veylith dari konfigurasi host dan tutup sesi yang menjalankannya.

## Pengujian

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Gunakan `--offline` pada perintah Cargo yang mengakses dependensi setelah cache tersedia. [Tes stdio](tests/stdio.rs) mencakup alur event, batas workspace, pergantian revisi, pembaruan subset, dan lokasi bukti pada bundle.

Untuk menguji host Rune setelah build release, gunakan PowerShell 7 dan CLI Rune. [Skrip uji](tests/rune.ps1) memakai profil sementara, fixture sintetis, dan penyedia loopback terprogram. Tambahkan `-Rune` dengan path CLI jika lokasinya berbeda.

```powershell
pwsh -NoProfile -File tests/rune.ps1 -Release -Restart
pwsh -NoProfile -File tests/rune.ps1 -Release -Refresh auto
pwsh -NoProfile -File tests/rune.ps1 -Release -Refresh manual
```
