# WaveFiles

[Istorija izmena po verzijama](CHANGELOG.md)

WaveFiles zadržava podešavanja, sesije i keš u postojećim folderima pod imenom `slintcommander`. Stara komanda ostaje dostupna kao prečica za `wavefiles`.

Brz, nativni **dual-pane file manager za Linux** — Rust + [Slint](https://slint.dev).
Total Commander tok rada (dva panela, F-tasteri) u modernom Explorer/Arke izgledu.

```
crates/
  core/   fm-core  — stanje i logika, bez ikakvog UI koda
    entry.rs     FileEntry (kompaktan red liste, bez PathBuf po stavci)
    sort.rs      natural sort ("file2" < "file10"), folderi uvek prvi, rayon > 20k stavki
    loader.rs    background čitanje foldera u batch-evima (256, pa 4096), statvfs na workeru
    tab.rs       istorija, selekcija, kursor (po imenu), filter, sort, skriveni fajlovi
    pane.rs      tabovi po panelu, Ctrl+Shift+T (reopen)
    workspace.rs 2 panela, aktivni panel, dual/single, clipboard, undo stack
    ops.rs       copy/move/trash/rename/mkdir/undo — blokirajuće, otkazive, sa progresom
    jobs.rs      jedan posao = jedan thread; Progress/Finished događaji
    places.rs    sidebar: bookmarks + /proc/self/mounts diskovi + nemontirani diskovi + telefoni
    volumes.rs   lsblk/udisksctl/gio sa timeout-om: mount/unmount diskova i MTP/gphoto2/AFC uređaja
    apps.rs      "Otvori sa": .desktop fajlovi + mimeapps.list, Exec= bez shell-a
    thumbs.rs    thumbnail-i: 3 radnika, LIFO red, keš na disku (~/.cache/slintcommander/thumbs)
    viewer.rs    Čitanje po stranicama, HEX prikaz i pretraga po blokovima
    preview.rs   Space preview: tekst i Markdown (64 KiB), slike, video kadar (ffmpeg), prva PDF strana (pdftoppm), spisak iz arhive (bsdtar), metapodaci
  ui/     slintcommander — Slint ekrani + most ka event loop-u
    ui/*.slint   theme, state (jedini UI<->Rust interfejs), toolbar, sidebar, pane, preview, dialog…
    src/ui.rs    Ui i moduli u src/ui/ za pojedinačne akcije
    src/model.rs lazy Slint modeli: red se formatira tek kad je vidljiv (100k stavki = ~30 formatiranih redova)
    src/keys.rs  tastatura
    src/theme.rs theme.conf override u runtime-u
```

## Stabilnost 0.2.1

Prije Copy i Move program sprema privatni izvještaj u `$XDG_STATE_HOME/slintcommander/transfers`
(obično `~/.local/state/slintcommander/transfers`). Ako upis izvještaja ne uspije, prenos se zaustavlja.
Pri normalnom završetku posla izvještaj se uklanja, uključujući otkazivanje i prijavljene greške.
Poslije pada aplikacije pregledaj navedene putanje, provjeri oba foldera prije ponovnog pokušaja.
„Skloni upozorenje“ mijenja nastavak prikazanih izvještaja iz .txt u .seen i čuva sadržaj.
Esc ostavlja upozorenje za naredno pokretanje.
Po pravilu se potvrđeni izvještaji čuvaju trajno. Pokretanje sa `WAVEFILES_SEEN_DAYS=90 wavefiles`
uklanja potvrđene izvještaje starije od 90 dana. Nepotvrđeni izvještaji ostaju sačuvani.
Izvještaj bilježi namjeru. Nema automatskog nastavka ni evidencije svakog prenesenog bajta.

## Stabilnost 0.2.0

* Kod prenosa između diskova program provjerava izvor i kopiju prije uklanjanja stavki.
  Poslije prekida provjeri oba foldera. Dio podataka može biti na jednom disku, a dio na drugom.
* Undo provjerava identitet stavki i može stati ako je neko u međuvremenu izmijenio fajl.
  Istorija važi samo u trenutnoj sesiji.
* Ako zatvaranje prozora bude zaustavljeno zbog prenosa, sačekaj završetak ili otkaži posao.
  Kad se posao zaustavi, ponovo zatvori prozor.
* Detalji su u [mapi koda](ARCHITECTURE.md).

## Build

Arch Linux: `makepkg -si` u ovom folderu (PKGBUILD je u korenu; instalira `/usr/bin/wavefiles`,
`.desktop` fajl i licencu).

Ručno:

```bash
# Arch
sudo pacman -S --needed rust cairo fontconfig libxkbcommon wayland libx11 mesa xdg-utils
cargo run --release -p slintcommander -- [LEVI_DIR [DESNI_DIR]] [--dual] [--frameless] [--theme FILE|light|dark]
cargo test --workspace
```

* Bez GPU-a / u VM-u: `SLINT_BACKEND=winit-software cargo run --release -p slintcommander`
* `FM_DEBUG_KEYS=1` ispisuje svaki taster koji stigne do aplikacije (korisno za debug WM prečica).
* Fajlovi se otvaraju preko `xdg-open` (`Enter`); `Shift+Enter` = Otvori sa… (izbor aplikacije).
* Mount/unmount diskova traži `udisks2` (`udisksctl`), telefoni/kamere `gvfs` + `gvfs-mtp` (`gio`) — oba opciona.
* Podrazumevano se startuje **jedan panel**; `F6` otvara drugi (`--dual` startuje sa dva).

## Tasteri

| | |
|---|---|
| **Paneli** | `F6` (ili `F3` / `Ctrl+Shift+D`) split uključi/isključi · `Tab` prebaci panel · `Ctrl+B` sidebar · `Ctrl+Shift+G` detalji ↔ grid |
| **Commander** | `F5` kopiraj → drugi panel · `Shift+F6` premesti → drugi panel · `F7` / `Ctrl+Shift+N` novi folder · `F8` / `Del` u korpu · `Shift+Del` trajno (traži potvrdu) · `F2` preimenuj |
| **Preglednik** | `Ctrl+F3` otvara fajl u zasebnom prozoru · `Ctrl+F` pretraga · `Enter` sledeći rezultat · `Esc` zatvori |
| **Explorer** | `Ctrl+C/X/V` · `Ctrl+Z` undo · `Ctrl+A` · `Space` preview (prati kursor) · `Enter` otvori · `Shift+Enter` otvori sa… · `Ctrl+Enter` folder u novom tabu · `Backspace` / `Alt+↑` gore · `Alt+←/→` istorija |
| **Putanja / filter** | `Ctrl+L` editabilna putanja (klik na prazan deo adresne linije isto) · `Ctrl+F` ili klik na lupu gore desno otvara filter (prazan se sam zatvori) · `Esc` briše filter |
| **Tabovi** (po panelu) | `Ctrl+T` novi · `Ctrl+W` zatvori · `Ctrl+Shift+T` vrati · `Ctrl+Tab` / `Ctrl+PgUp/PgDn` · `Ctrl+1…9` · srednji klik zatvara |
| **Selekcija** | `Shift+↑/↓/PgUp/PgDn/Home/End` opseg · `Insert` toggle + dole · `Ctrl+klik` · `Shift+klik` · desni klik otvara meni (selekcija se i dalje menja sa `Insert` / `Ctrl+klik`) |
| **Ostalo** | `Ctrl+H` skriveni fajlovi · `Ctrl+R` osveži · `Ctrl+Q` izlaz |

Bezbednosna pravila: kopiranje/premeštanje **nikad ne prepisuje** (sudar → `ime (copy).ext`), folder se ne
može kopirati/premestiti u samog sebe, `Delete` ide u freedesktop korpu i može se poništiti (`Ctrl+Z`),
otkazano kopiranje ne ostavlja polu-fajl.

## Prilagodljive prečice (K26)

Otvori **Podešavanja → Prečice**. Upiši kombinaciju kao tekst, na primer
`Alt+P` za paletu komandi, pa izaberi **Sačuvaj**. Izmena važi odmah i
posle ponovnog pokretanja. Naziv komande prati njena početna kombinacija.
Prazno polje isključuje tu prečicu. Ako komanda ima više prečica, svaka je
zaseban red. **Vrati početne prečice** menja samo prečice u obrascu.
**Otkaži** odbacuje promene.

- Koristi Ctrl ili Alt uz slovo A–Z ili zarez. Možeš dodati Shift ili kombinovati
  Ctrl i Alt. Tasteri F1–F12 rade i samostalno.
- Istu kombinaciju ne mogu koristiti dve komande. Za zamenu dve prečice
  izmeni oba polja pre čuvanja. Sistemske prečice može presresti radna površina.
- Prečice važe u panelima. Navigacija strelicama, Tab, Enter, Delete,
  Shift+Delete i Ctrl+1–9 ostaju fiksni. Tabele ispod prikazuju početne vrednosti.
- Izmene se čuvaju u `$XDG_CONFIG_HOME/slintcommander/keys.conf`, obično
  `~/.config/slintcommander/keys.conf`. Pri ručnoj izmeni upiši po jednu
  stavku u red, npr. `palette = Alt+P` ili `sidebar =`. Nedostajuće stavke
  koriste početne vrednosti. Ako su kombinacije neispravne ili duplirane,
  program pri pokretanju prijavljuje problem i koristi početne prečice.

## Paleta komandi (K25)

Pritisni **Ctrl+Shift+P** dok je aktivan panel ili klikni na dugme sa tri linije
pored Podešavanja. Unesi deo naziva ili prikazane prečice, npr. `podesavanja`,
`pronadji` ili `Ctrl+B`. Reči mogu biti u različitom redosledu.

Strelice ↑ i ↓ biraju rezultat, Enter ili klik pokreće komandu, a Esc zatvara paletu.
Paleta uključuje komande menija na desni klik, uključujući sopstvene komande.
Izbor zavisi od aktivnog foldera, označenih stavki, broja panela i aktivnog prenosa.
Za poređenje i sinhronizaciju foldera prvo uključi drugi panel tasterom F6.

## Desni klik meni, terminal, arhiver

Desni klik na red ili na prazan prostor otvara meni (isto: taster `Menu` ili `Shift+F10`):
Open, Open in new tab / Open with…, **Open terminal in this folder / here**, Copy, Cut, Paste,
Rename, Move to trash, **Compress…**, **Extract here** (samo za arhive), New folder, Refresh, Settings…
`F4`, `F9` (ili `Ctrl+Alt+T`) otvara terminal u trenutnom folderu.

**Settings** (zupčanik u toolbar-u ili `Ctrl+,`) — čuva se u `~/.config/slintcommander/settings.conf`:

- *Appearance → Language* — izaberi **Srpski (latinica)** i klikni **Save**. Za povratak na engleski
  otvori **Podešavanja → Izgled → Jezik**, izaberi **English** i klikni **Sačuvaj**. Izbor se pamti
  i prevod je ugrađen u program. Početni jezik je engleski.
- *Terminal*: Auto-detect (`$TERMINAL`, pa `xdg-terminal-exec`, pa prvi pronađen od foot, alacritty, kitty,
  wezterm, ghostty, konsole, gnome-terminal, xfce4-terminal, …), konkretan terminal sa liste instaliranih,
  ili *Custom command* sa `{dir}` (npr. `alacritty --working-directory {dir}`).
- *Archive manager*: Auto-detect (file-roller, ark, engrampa, xarchiver), konkretan, *Custom command*
  (dva šablona: compress sa `{files}` i extract sa `{archive}` / `{dir}`, npr. `moj-arhiver pack {files}`;
  ako šablon nema `{files}` / `{archive}`, dodaju se na kraj), ili *Built-in*
  (bez prozora: bsdtar / 7z / zip+unzip; pravi `ime.zip` pored fajlova, a extract ide u novi folder
  `ime-arhive/` — nikad preko postojećeg).

Ništa ne ide kroz shell: imena fajlova su uvek zasebni argumenti.

### Sopstvene komande (K24)

U **Podešavanja → Programi → Komande na desni klik** unesi jednu komandu,
klikni **Dodaj**, pa **Sačuvaj**. Za uklanjanje izaberi **Ukloni** i sačuvaj.
Primeri za instalirane programe su `VLC = vlc %f` i `VS Code = code %d`.

- `%f` označava putanju jedne izabrane stavke. Komanda se sakriva kad je izbor prazan ili višestruk.
- `%d` označava otvoreni folder aktivnog panela. Komanda radi i na praznom prostoru.
- Koristi samostalne argumente i dvostruke navodnike za tekst sa razmacima.
  Program se pokreće direktno, bez automatskog pokretanja komandne ljuske.
  Koristi samo pouzdane programe. Komande se izvršavaju odmah po kliku i Ctrl+Z
  u WaveFilesu ne poništava njihove izmene.
- Komande su dostupne u običnim folderima. Izostavljaju se za putanje koje
  traženi argument ne može da predstavi kao UTF-8.


## Sidebar, Properties, prikazi

- Sidebar ima tri grupe sa okvirom: **Places**, **Devices** (diskovi, telefoni), **Bookmarks** (tvoji folderi).
  Desni klik na stavku: Open / Open in new tab / terminal / **Remove from Places** (ne briše folder,
  samo ga sklanja; sklonjene default stavke vraća desni klik na prazan prostor → *Restore default places*).
  Folder ubacuješ u Bookmarks desnim klikom → *Add to Places* ili prevlačenjem na grupu. Čuva se u `places.conf`.
- Diskovi imaju traku zauzeća preko cele širine (puni se sleva, crvena preko 90 %). Dugme ⏏ pod mišem kaže
  šta radi: **Eject** za USB / izmenljive diskove, **Unmount** za ugrađene, **Disconnect** za telefon i mrežu.
- Širina sidebara se menja prevlačenjem njegove desne ivice (pod mišem postane plava), pamti se, a dupli
  klik na ivicu vraća 210 px. U Settings → SIDEBAR prevlačenje može da se isključi i širina upiše brojem.
- **Recent** (`recent://`): fajlovi korišćeni u poslednje vreme, grupisani Today / Yesterday / Last week…,
  kolona *Last used*. Čita listu GTK programa (`recently-used.xbel` — GNOME, Xfce, Cinnamon, većina GTK
  aplikacija), KDE-ov `RecentDocuments` i fajlove koje je otvorio WaveFiles. `Delete` i *Remove from
  Recent* samo sklanjaju fajl sa liste (fajl ostaje; ako ga opet otvoriš, vraća se); *Move to trash* je u meniju.
- **Kursor posle ulaska u folder nije aktivan:** nijedan red nije označen, pa `Delete`, `F2`, `F5`… ne rade
  ništa („Nothing is selected“) dok ne klikneš red ili pritisneš strelicu (prva strelica samo pokaže kursor).
  `Esc` ili klik na prazno mesto vraćaju to stanje. Find files (pretraga kroz podfoldere) ima svoju ikonicu.
- Desni klik → **Properties**: velika ikonica ili sličica, ime, vrsta i kartice koje zavise od izbora.
  *General*: tip (i MIME), lokacija (klik otvara folder sa fajlom pod kursorom), veličina i veličina na disku,
  sadržaj foldera (računa se u pozadini), dimenzije i datum snimanja slike, kreiran / menjan / otvaran, i
  slobodan prostor diska sa trakom. *Permissions* (kao u Nemu): vlasnik i grupa, pristup za vlasnika, grupu
  i ostale (fajl: None / Read only / Read and write; folder: List files only / Access files / Create and
  delete files), *Allow running this file as a program*; promena važi odmah (chmod), samo vlasniku.
  *Open with*: program za sve fajlove te vrste.
- **Svojstva → SHA-256** (K31). Izaberi jedan običan fajl i klikni **Izračunaj SHA-256**.
  Rezultat možeš da kopiraš dugmetom **Kopiraj**. Računanje se obavlja u pozadini
  i prekida se zatvaranjem prozora. Ako se fajl promeni tokom čitanja, ponovi računanje.
- **Svojstva → Zauzeće**. Za jedan folder prikazuje pet najvećih neposrednih podfoldera
  sa svim njihovim sadržajem, zbir preostalih podfoldera i fajlove u samom folderu.
  Procenti se računaju po zauzetim blokovima fajlova. Simboličke veze se ne prate.
  Više tvrdih veza do istog fajla računa se više puta. Ako neka stavka nije čitljiva ili pretraga dostigne granicu od
  500.000 stavki pre kraja obilaska, pregled je označen kao delimičan.
- Prikazi (toolbar, sa tooltip-ima): Details, Compact list, Icons, Thumbnails; `Ctrl+Shift+G` ih menja redom.
- **Podešavanja → Prikazi → Kolone u prikazu Detalji** (K29). Uključi ili isključi veličinu, datum izmene, tip i dozvole. Strelicama ↑ i ↓ promeni redosled, a brojem podesi širinu od 64 do 320 px. Naziv uvek ostaje prvi. Uži panel privremeno skriva kolone zdesna. **Vrati kolone** vraća početni raspored. **Sačuvaj** primenjuje izbor na oba panela i čuva ga za sledeće pokretanje.
- Klik na prazan prostor u listi poništava selekciju (`Ctrl` je zadržava).
- Mount diska: ako udisks traži dozvolu, a nema polkit agenta, dijalog kaže šta da uradiš
  (polkit agent u autostart-u, `user` u fstab-u, Windows *Fast Startup* / `ntfsfix`, `ntfs-3g`).

## Sličice videa i PDF dokumenata

U prikazima **Icons** i **Thumbnails** video dobija kadar i trajanje kad je dostupno,
a PDF prikazuje prvu stranicu. Na Arch Linuxu za video koristi `ffmpeg` (uključuje
`ffprobe`), a za PDF `poppler` (`pdftoppm`). Ako alat nedostaje ili obrada ne uspije,
ostaje obična ikona. Limit veličine izvorne slike ne primjenjuje se na filmove.

Keš u `~/.cache/slintcommander/thumbs` koristi do 512 MiB za sličice.
Program provjerava keš na pokretanju i prilikom upisa, uklanja sličice nekorištene
30 dana i oslobađa prostor počevši od najstarijih. Izvorne fajlove ne mijenja.
U **Settings → Gallery & thumbnails** možeš isključiti sličice ili očistiti keš.

## Ctrl+V u folderu

Ctrl+V ili Paste iz menija prvo provjerava kopirane fajlove. Ako je na clipboardu
slika, otvara se dijalog za čuvanje kao PNG. Običan tekst se čuva kao UTF-8 TXT.
Datum i vrijeme su dio predloženog imena. Izmijeni ime po želji i pritisni Enter
za čuvanje ili Escape za odustajanje. Ako je ime zauzeto, program predlaže
slobodno ime. Ctrl+Z vraća neizmijenjeni novi fajl u kantu.

Podržani su PNG na X11 i PNG, JPEG, WebP i BMP preko Wayland data-control.
Granice su 8 MiB za tekst, 40 miliona piksela za slike i 64 MiB za ulaznu sliku
preko Waylanda. U polju za unos Ctrl+V i dalje uređuje tekst.

## Miš: drag & drop

Prevlačenje između panela, na tab ili na Places pita **Move / Copy / Cancel** (`Ctrl` = odmah copy; unutar
istog panela na folder = odmah move; isključivo u Settings). Dok držiš stavku vidi se traka pri dnu i badge
(`+` copy, `→` move) kraj kursora.

Na Waylandu i X11 drži lijevo dugme i prevuci odabrane fajlove preko ivice prozora do druge aplikacije.
Uz kursor se prikazuje naziv fajla ili broj odabranih stavki u bojama aktivne teme.
Ako je drugi prozor iza prvog, drži lijevo dugme i pritisni Alt pa Tab.
Od tog trenutka druga aplikacija dobija ponudu za kopiranje (`text/uri-list`). WaveFiles
zadržava originale. Za povratak na unutrašnje prevlačenje otkaži gest i započni novi.
Za Wayland je potreban `wl_data_device_manager` verzije 3 ili novije.

*Copy* stavlja fajlove i u sistemski clipboard kao `text/uri-list`
i `x-special/gnome-copied-files` na Waylandu. Ctrl+V prihvata lokalne fajlove iz drugih aplikacija.
Na Waylandu Ctrl+X koristi GNOME i KDE oznake za premještanje. Za spoljni Cut traži se potvrda prije prenosa. Na X11 Cut ostaje interni.
Ako Wayland data-control nije dostupan, program pokušava preko X11.


Povuci fajl(ove) na drugi panel, na folder ili na tab: **bez tastera = premesti**, **`Ctrl` = kopiraj**
(`Shift` = premesti). Više selektovanih stavki se vuče zajedno (pritisak na već selektovanu stavku čuva selekciju).
Premeštanje se poništava sa `Ctrl+Z`. Ispuštanje u isti folder u kome stavke već jesu ne radi ništa.
Fajlovi iz drugih aplikacija se još ne primaju (Slint to već podržava preko `DataTransfer`, nije ožičeno).

## Sidebar: diskovi i telefoni

Nemontirani fajl-sistemi (osim EFI/swap/LUKS/RAID) pojavljuju se prigušeno — klik ih montira kroz `udisksctl`
(bez root-a, polkit) i otvara. Montirani u `/run/media` i `/media` imaju dugme za izbacivanje. Telefoni (MTP, gphoto2,
AFC) dolaze iz `gio mount -li`; klik = `gio mount`, sadržaj se otvara kroz gvfs-fuse
(`$XDG_RUNTIME_DIR/gvfs/mtp:host=…`). Svaki spoljni alat ima timeout, pa viseći daemon ne blokira ništa.

## Tema (boje tvog WM-a)

Gotovi preseti: `--theme light` i `--theme dark` (`crates/ui/themes/*.conf`; `scheme = light` prebacuje i
scrollbar-e/widgete). Svoje boje:

Tokeni su na jednom mestu: `crates/ui/ui/theme.slint`. Bez rebuild-a: `~/.config/slintcommander/theme.conf`
(ili `--theme FILE`):

```ini
bg        = #18181b
panel     = #1f1f23
elevated  = #27272a
border    = #3f3f46
text      = #e4e4e7
text-dim  = #a1a1aa
accent    = #3b82f6
selection = #3b82f638   # 8 cifara = sa alfom
hover     = #ffffff0f
danger    = #ef4444
folder    = #e0a93b
font-size = 13
row-height = 26
```

WM integracija: WM class / app_id je `wavefiles`. `--frameless` uklanja dekoracije (pomeranje prozora
prepušta WM-u, npr. Alt+drag; Slint nema API za drag bez winit-unstable feature-a).

## Ikone: ugrađene ili tema ikona

Podrazumevano su to ugrađene linijske ikone u bojama tvoje teme (arhive su ljubičaste,
boja `archive` u `theme.conf`). U **Settings → Icons** možeš izabrati bilo koju instaliranu
freedesktop temu ikona (Papirus, Adwaita, Breeze, Humanity…); važi odmah, bez restarta.

* Teme se traže u `~/.icons`, `$XDG_DATA_HOME/icons` i `$XDG_DATA_DIRS/icons`.
* Tip fajla dolazi iz shared-mime-info baze (`/usr/share/mime`), pa `a.tar.gz`, `.mp3`, `.sh`…
  dobijaju prave ikone; folderi Documents / Music / Pictures / Videos / Downloads / Desktop
  imaju posebne ikone ako ih tema ima.
* Nasleđivanje (`Inherits`), veličine (Fixed / Scalable / Threshold) i `hicolor` rade po
  Icon Theme specifikaciji. Ako tema nema neku ikonu, prikazuje se generička iz iste teme.
* Ikone teme crta sama tema, pa ne prate boje tvoje teme (za tamnu temu uzmi npr. `Papirus-Dark`).
  Sidebar i toolbar i dalje koriste ugrađene ikone.

## Program za vrstu fajla

* **Properties** jednog fajla ima *Program for every PDF file (application/pdf)*: izaberi program i **Apply** —
  od tada se svi fajlovi te vrste otvaraju njim (Enter, dupli klik, Open). Na vrhu liste su programi koji
  podržavaju tu vrstu, ispod njih sve ostale instalirane aplikacije. Izbor se upisuje u
  `~/.config/mimeapps.list` (`[Default Applications]`), pa važi i za `xdg-open` i druge programe;
  ostatak tog fajla ostaje netaknut.

## Bezbednost i sigurnost podataka (audit)

* Preimenovanje, premeštanje i grupno preimenovanje nikad ne prepisuju postojeći fajl (`RENAME_NOREPLACE`).
  Ako grupno preimenovanje pukne na pola, sve se vraća kako je bilo.
* *Replace* stare stvari šalje u kantu, nikad ne briše zauvek, i odbija da u kantu pošalje folder u kom je sam izvor.
  Undo (Ctrl+Z) pokušava da vrati i prethodnu verziju iz kante. Ako vraćanje ne uspije, provjeri kantu.
* Arhive se pre otvaranja proveravaju: odbijaju se `..`, apsolutne putanje, fajlovi koji bi se raspakovali
  *kroz link* (link `x → negde` pa `x/fajl`), više od 8 GiB ili više od slobodnog prostora.
* U kantu se ne može pisati direktno. Izmene ZIP i TAR arhiva opisane su u K34.
* Keš sličica i `session.conf` su čitljivi samo tebi.
* **Imena koja nisu UTF-8** (stari Windows diskovi, ZIP-ovi): prikazuju se kao `dokument_\xE8.txt`, a sve operacije
  (kopiranje, brisanje, kanta i Restore, preimenovanje, pretraga, galerija) rade nad pravim bajtovima imena.
* **Copy as path:** ime sa novim redom ili nevažećim bajtovima se kopira kao `$'…'` — nalepljeno u terminal
  (bash/zsh) nikad ne pokreće komandu i daje tačno to ime.
* **Pokretanje samo uz pitanje:** Enter / dupli klik na program (ELF, AppImage), izvršnu skriptu (`#!`) ili `.desktop`
  fajl van Applications otvara pitanje *Cancel / Open as text / Run / Run in terminal* (za `.desktop` prikazuje i šta
  bi pokrenuo). Podrazumevano je *Cancel*. Fajlovi sa USB-a kojima je samo x bit uključen (PDF, slike…) se otvaraju normalno.
* **Kopiranje ne prati linkove:** ide preko file deskriptora (`openat` + `O_NOFOLLOW`), pa ni zamena foldera
  symlinkom usred kopiranja ne može da ga preusmeri; postojeće ime (ni link) se nikad ne prepisuje; novi folder je
  privatan (0700) dok se puni. Čuvaju se dozvole i vreme izmene fajlova i foldera.
  Trajno brisanje takođe nikad ne prati link (briše se link, ne ono na šta pokazuje).
  *Replace* (spajanje foldera) radi isto preko otvorenih foldera: symlink na mestu očekivanog foldera ide u kantu,
  a ne spaja se kroz njega; staro se šalje u kantu samo ako je putanja i dalje baš taj fajl.
* Premeštanje na drugi disk: ako kopiranje ne uspe, briše se samo ono što je to kopiranje napravilo — fajl koji je
  već postojao pod tim imenom ostaje.
* Tar sa **hard linkom ka fajlu van arhive** (`x link to ../../etc/shadow`) se ne otvara.
* Slike: odbijaju se „dekompresione bombe“ (strana > 16 384 px ili > 256 MB za dekodiranje) i u sličicama i u preview-u.
* **Fuzz testovi:** svi parseri tuđeg ulaza (EXIF, `.trashinfo`, `.desktop`, `mimeapps.list`, izlaz tar/unzip/7z,
  lsblk/gio, settings, session, upit pretrage, imena fajlova) dobijaju nasumične i izmenjene ulaze; `cargo test`
  pušta po 3 000 po parseru, `FUZZ_ITERS=2000000 cargo test --release -p fm-core fuzzing` duže,
  a `fuzz/` je cargo-fuzz projekat za višesatno fuzzovanje (vidi `fuzz/README.md`).
* **Specijalni fajlovi** (named pipe / FIFO, socket, uređaj) se nikad ne otvaraju „naslepo“: preview, sličice,
  Galerija, Properties, pretraga po sadržaju i prepoznavanje tipa ih otvaraju sa `O_NONBLOCK` i odbijaju sve što nije
  običan fajl, pa FIFO nazvan `pesma.txt` ili `slika.jpg` ne može da zamrzne program. Enter / Open with na njemu
  javlja „… is a named pipe (FIFO) — there is nothing to open“ umesto da pokrene browser koji bi visio.
* **Obrisan folder koji gledaš:** tab sam prelazi na najbliži roditeljski folder koji postoji („“sub” is gone —
  showing “Stress”“), umesto prazne liste. Folder bez dozvole piše *You don't have permission to open “x”*.
* **Ako program ipak pukne**, šta se desilo (poruka + backtrace) se dopisuje u `~/.cache/slintcommander/crash.log` —
  pošalji mi taj fajl.
* Testovi koji diraju pravu kantu se ne pokreću sami; ručno:
  `HOME=/tmp/x XDG_DATA_HOME=/tmp/x/data cargo test -p fm-core -- --ignored --test-threads=1`.

## Pretraga, grupno preimenovanje, sitnice

* **Pretraga** (`Ctrl+Shift+F` ili lupa u toolbaru): traži u tekućem folderu i svim podfolderima, na pozadinskoj niti.
  Rezultati se pojavljuju dok traje, u istom tabu, sa putanjom (`Docs/2026/racun.pdf`) — na njima rade
  F5/F6, Delete, Enter, preview, preimenovanje. `Esc` ili `Backspace` vraća u folder. Sintaksa:
  reči (`racun jun`, `"tačna fraza"`, `IMG_*.jpg`), `ext:pdf,docx`, `size:>10M` / `size:<500k`,
  `type:dir` / `type:file`, `newer:7d` / `older:1y`, `text:"u sadržaju"` (tekstualni fajlovi do 20 MB).
  Skriveni folderi samo uz Ctrl+H; najviše 20 000 rezultata.
* **Brza pretraga Home foldera** (K33). Pritisni `Ctrl+Shift+I` ili u običnoj pretrazi
  uključi **Pretraži ceo Home folder pomoću plocate**. Unesi deo imena, npr. `račun ext:pdf`.
  Prvi upit po imenu pravi privatni indeks putanja u `~/.cache/slintcommander/home.plocate`
  (odnosno ispod `$XDG_CACHE_HOME`). To može potrajati. Sledeći upiti koriste isti indeks.
  Za nove ili preimenovane fajlove označi **Osveži indeks pre pretrage**. Obrisane putanje se preskaču.
  Za pravljenje indeksa potreban je paket `plocate`. Ako alat nije dostupan, za pretragu sadržaja
  ili za upit bez dela imena, WaveFiles obilazi Home direktno. Mrežni sistemi
  fajlova mogu biti izostavljeni iz indeksa. Obična pretraga foldera ostaje dostupna.
  `Esc` prekida pretragu i prikazuje Home. Za povratak u prethodni folder koristi `Alt+←`.
  Merenje pretrage i sortiranja rezultata pokreni sa `cargo run -p fm-core --example index_bench -- wavefiles`.
* **Grupno preimenovanje:** F2 dok je selektovano više stavki. Šablon `[N]` ime · `[E]` ekstenzija ·
  `[C]` brojač (od / cifre) · `[P]` roditeljski folder, plus Nađi → Zameni. Pregled uživo pokazuje staro → novo
  i crveno označava sudare (isto ime dva puta, ime koje već postoji). Radi u dva koraka (zamena a↔b radi), `Ctrl+Z` vraća.
* **X na poslednjem tabu** u podeljenom prikazu zatvara taj panel (F6 ga vraća).
* **Srednji klik** na folder (lista ili ikone) otvara ga u novom tabu u pozadini. **Copy as path** u meniju (putanje kao tekst,
  jedna po redu, pod navodnicima kad treba; poruka dole pokazuje šta je kopirano). Koristi `wl-copy`
  (Wayland) / `xclip` (X11) ako su instalirani — tada tekst ostaje i kad zatvoriš program — a bez njih
  kopira sam prozor. Kolona po kojoj je sortirano je obojena kad redosled nije Name ↑.
  Properties pokazuje i **Size on disk**.

## Grupe po datumu i Galerija

* **Grupisanje po datumu** (kao Downloads u Windows Exploreru): *Today, Yesterday, Earlier this week, Last week,
  Earlier this month, Last month, Earlier this year, A long time ago* (nedelja počinje ponedeljkom).
  Grupiše se po tome **kad je stavka stigla ili izmenjena — šta je novije** (birth time + mtime): raspakovana arhiva
  ili preuzet fajl sa starim datumom izmene je „Today“, iako kolona Modified pokazuje stari datum.
  Downloads je grupisan podrazumevano; za bilo koji folder: desni klik na prazno → *Group by date* / *Don't group*
  (pamti se po folderu u `~/.config/slintcommander/groups.conf`). Unutar grupe važi izabrano sortiranje.
* **Naslov grupe:** klik na strelicu (ili dupli klik, ili `Enter`) skuplja/širi grupu, klik na naziv selektuje sve u njoj
  (`Ctrl` dodaje). U listi `←` skuplja, `→` širi. Meni: *Collapse all / Expand all groups*. Radi u listi i u ikonama;
  u ikonama ↑/↓ prelaze i preko naslova.
* **Gallery** (Places): sve slike iz izabranih foldera (podrazumevano XDG *Pictures*, sa podfolderima), najnovije prve,
  grupisane po mesecima, u **poravnatim redovima** kao Google Photos / Windows 11: slike zadržavaju svoj oblik, svaki
  pun red je tačno širok kao prozor, oko 170 px visok (EXIF rotacija uračunata). Sličice su 400 px, oštre.
  Meseci su na jeziku sistema (`LC_TIME`/`LANG`: *novembar 2026* za sr_RS@latin, ćirilica za sr_RS, hr, bs, de, en).
  Desno je **vremenska linija** sa godinama: klik na godinu skače tačno na nju, klik/povlačenje po traci skroluje. JPEG-ovi idu po **datumu snimanja** (EXIF),
  ostalo po datumu izmene. Folderi: Settings → GALLERY, odvojeni sa `;` (npr. `~/Pictures; ~/Phone/DCIM`).
  Desni klik na sliku: Open, Open with, **Open file location**, Copy, Copy as path, Rename, Move to trash, Properties.
  Posle brisanja ili preimenovanja galerija se osveži samo za taj folder (ne skenira sve slike ponovo),
  a kursor pređe na sledeću sliku. `wavefiles gallery://` i `wavefiles trash:///` otvaraju ta mesta.
  Adresa je `gallery://`. Ograničenje: do 50 000 slika; video snimci i HEIC nisu uključeni (nemaju sličice ovde).

## Arhive, konflikti, kanta, sesija

* **Arhive kao folderi** (kao Total Commander): `Enter` na `.zip`, `.tar.gz/.xz/.zst/.bz2`, `.7z`, `.rar`, `.jar`, `.cbz`
  ulazi u arhivu; putanja gore pokazuje `… › Paket.zip › Dokumenti`, `Backspace` izlazi nazad na fajl.
  WaveFiles prikazuje kopiju iz `~/.cache/slintcommander/archives`. F5, Ctrl+C i prevlačenje
  kopiraju stavke napolje. Premeštanje iz arhive takođe kopira. WaveFiles odbija otvaranje
  arhiva sa `..` ili apsolutnim
  putanjama i arhiva koje bi zauzele više od 8 GiB ili slobodnog prostora. Alati: `bsdtar`
  (libarchive, na Archu uvek tu), pa `7z`, `unzip`, `tar`. Arhive sa lozinkom → Extract. Keš stariji od dana se briše na startu.
* **Izmena ZIP i TAR arhiva** (K34). Otvori ZIP, TAR, TAR.GZ, TAR.BZ2 ili TAR.XZ i prevuci fajl
  ili folder u željeni podfolder. Možeš koristiti i F5 iz drugog panela ili Ctrl+V. Potvrdi dodavanje.
  Originali ostaju na mestu. Ako ime već postoji, cela izmena se otkazuje. Za uklanjanje koristi
  Delete ili desni klik → Ukloni iz arhive. **Posle potvrde nema kante ni poništavanja.**
  WaveFiles preko Pythona pravi privremenu arhivu pored originala, proverava je raspakivanjem i tek tada
  zamenjuje original. Potreban je prostor za obe kopije. Izmena ne podržava šifrovane i ugnježdene arhive,
  linkove, duplirana imena i posebne tipove fajlova. Ako je drugi program promenio arhivu, otvori je ponovo.
* **Konflikti pri kopiranju/premeštanju** (F5, F6, paste, drag): ako ime već postoji, pita
  *Replace* (folderi se spajaju; zamenjeni fajlovi idu **u kantu**, ne brišu se) / *Skip* / *Keep both* (`ime (copy)`).
  Kopija u isti folder je i dalje duplikat bez pitanja.
* **Trash** u Places: sadržaj kante, desni klik → *Restore* (vraća na staro mesto; ako je ime zauzeto, kaže koje),
  *Delete permanently*, a na praznom mestu *Empty trash*. `Delete` u kanti briše zauvek uz potvrdu.
  Prevlačenje na Trash u sidebaru = baci u kantu.
  Kanta prikazuje **sve kante**: kućnu i `.Trash-$UID` / `.Trash/$UID` svakog montiranog diska (tamo
  završi Delete na USB disku ili drugoj particiji), i uvek prikazuje skrivene stavke (obrisan `.config`
  mora da se vidi da bi se vratio). *Empty trash* briše i ono što drugi alati preskaču: stavke bez
  `.trashinfo` zapisa, foldere bez dozvole za pisanje (Go module cache, raspakovane arhive — vlasniku
  se pred brisanje vrati `rwx`, preko deskriptora, bez praćenja linkova), zaostale `.trashinfo` zapise
  i KDE-ov `directorysizes`. Šta ipak ne može (npr. root-ov fajl), navede se imenom, a ostalo se obriše.
* **Sesija:** tabovi oba panela, aktivni tab i podela se pamte pri izlasku i vraćaju na startu
  (`~/.config/slintcommander/session.conf`). Ne važi kad zadaš folder u komandnoj liniji;
  Settings → *Reopen the tabs of the last session* isključuje.

## Sidebar, kucanje, preimenovanje

* **Places:** Home, Desktop, Downloads, Documents i **Applications**. `/`, `/mnt` i `/run/media` su izbačeni
  (Devices ih već pokazuje). **Remote** je posebna grupa: Network + svaki trenutno montiran share (`music on nas`).
* **Applications po kategorijama** (kao pcmanfm-qt): Accessories, Education & Science, Games, Graphics, Internet,
  Office, Programming, Sound & Video, Preferences, System Tools, Other — kategorije i aplikacije imaju ikonice iz
  teme ikona (izabrane u Settings, a inače tvoje sistemske GTK/LXQt teme). Adresa je `menu://applications/…`,
  a kanta `trash:///`; obe se mogu i ukucati u adresnu liniju. Dupli klik / Enter pokreće program; konzolni
  programi (`Terminal=true`, npr. htop) se otvaraju u tvom terminalu. Pravi se iznova pri svakom ulasku
  (fascikle sa linkovima u `~/.cache/slintcommander/applications`), pa se nove aplikacije odmah vide.
* **Bookmarks primaju i fajlove** (xlsx, docx, pdf…): prevuci ih na grupu ili desni klik → *Add to Bookmarks*.
  Klik ih otvara podrazumevanim programom; desni klik → *Open containing folder*.
* **Kucanje filtrira** (kao pcmanfm-qt): u listi samo počni da kucaš — prikazuju se samo fajlovi koji odgovaraju,
  `↓` vraća u listu, `Esc` poništava. (Space je i dalje brzi pregled.)
* **F2** selektuje samo ime bez ekstenzije (`Odmor.jpeg` → `Odmor`; `arhiva.tar.gz` → `arhiva`).
* **Desni klik u svakom tekst polju** (rename, filter, adresa): Undo, Redo, Cut, Copy, Paste, Delete, Select all.

## Selekcija, drag & drop, adresna linija

* **Selekcioni kvadar:** levi klik na prazno mesto u panelu (ispod fajlova ili između ikona) i vuci.
  Radi u svim prikazima; `Ctrl` zadržava postojeću selekciju. Ceo red fajla je „ručka“ za drag & drop.
* **+ / − značka:** kad već nešto imaš selektovano, prelaskom miša preko fajla pojavi se u uglu `+`
  (dodaj u selekciju) ili `−` (izbaci iz selekcije); klik na značku = isto što i `Ctrl+klik`.
* **Drag u druge programe (Firefox, plejer…):** Slint 1.x to još ne ume (drag radi samo unutar programa; u razvoju
  je u winit-u). Zamena: desni klik → **Drag out to another app…** otvara mali prozor sa tvojim fajlovima koje
  možeš ispustiti bilo gde. Treba helper: `yay -S ripdrag` (ili `dragon-drop`). Bez njega: Copy pa paste u drugom programu.
* **Drop na bilo koji red** u panelu ide u taj panel (folder-red prima fajl unutra). Folder(i) prevučeni bilo gde preko grupe
  Bookmarks (i preko postojećeg bookmarka) samo dodaju prečicu, nikad ne premeštaju u taj folder; fajlovi se
  i dalje mogu ispustiti *u* bookmarkovani folder.
* **Adresna linija** je na vrhu panela, a tabovi ispod nje (aktivni tab je iste boje kao lista, pa
  izgledaju kao jedan list). Putanja je zaobljeno polje sa folderima na koje se klikće:
  `Home › Downloads › Projekti`, a disk / telefon / mrežni share počinje svojim imenom
  (`Kingston 32 GB › Slike`) umesto `/ › run › media › …`. Klik na `›` posle foldera otvara listu
  njegovih podfoldera (onaj iz trenutne putanje je prvi) da skočiš u njih. Dugačka putanja drži kraj
  na vidiku i bledi na početku. Klik na prazan deo polja (ili `Ctrl+L`) daje putanju za kucanje.
* **Kucanje putanje** (`Ctrl+L`) — ispod se nude folderi koji je nastavljaju
  (`/home/alen/.c` → `.cache  .cargo  .config`). `Tab` dopunjava do onoga što svi predlozi dele
  (ili uzima jedini / označeni), `↑ ↓` biraju, `Enter` na označenom ide u taj folder, klik takođe.
  Skriveni folderi se nude kad prvo slovo dela koji kucaš ima tačku.
* **Places:** *Network* (gvfs: Windows/SMB, SFTP, FTP, NFS…) i *Applications* (`/usr/share/applications`).
  Otvori **Udaljeno → Poveži se sa serverom…** ili pritisni **Ctrl+K**.
  Primeri su `smb://nas/share` i `sftp://ana@server:2222/home/ana`.
  Označi **Sačuvaj SFTP ili SMB adresu u bočnoj traci** za kasniji pristup jednim klikom.
  WaveFiles čuva adresu pre pokušaja povezivanja, pa server ostaje dostupan i kada je trenutno van mreže.
  Dugme × uklanja adresu iz spiska. Postojeća veza i podaci u sistemskom privesku ostaju dostupni.
  Adrese su u `~/.config/slintcommander/servers.conf` odnosno ispod `$XDG_CONFIG_HOME`.
  Unesi lozinku samo u sistemski prozor za prijavu. Ako GVfs ponudi pamćenje lozinke,
  izaberi željeno trajanje. Za trajno čuvanje potreban je aktivan servis Secret Service,
  na primer GNOME Keyring. WaveFiles ne upisuje lozinke u spisak servera.
  Za grafičku prijavu koristi `gvfs`, `gtk3` i `python-gobject`, a za SMB i `gvfs-smb`.
  Potreban je gvfs-fuse za otvaranje mrežne putanje u panelu.
  Bez GTK dijaloga program pokušava neinteraktivni `gio mount` i otvara koren GVfs-a.
  Provere pomoćnog programa bez mreže pokreću se sa `python3 -I crates/core/tests/test_mount_server.py`.

## Kako je izbegnut freeze

* Čitanje foldera, `statvfs`, preview, copy/move/trash/undo, listanje diskova — **uvek na worker thread-u**.
* UI thread radi samo: sort/filter liste u memoriji (rayon paralelno > 20k) i formatiranje ~30 vidljivih redova.
* Prvi batch od 256 stavki stiže odmah; lista se gradi inkrementalno (throttle 150 ms), pa 100.000 fajlova
  izgleda "gotovo" za delić sekunde, a UI se ne blokira ni dok traje učitavanje.
* `inotify` (notify crate) prati samo foldere koji su na ekranu, debounce 350 ms.
* **Skrol (Galerija i Thumbnails):** mreža je `ScrollView` čije su pozicije redova tačno izračunate u Rust-u
  (nema procene visine kao kod `ListView`, pa traka i sadržaj više ne „skaču“); model drži samo vidljive redove
  plus po jedan ekran rezerve i menja ih postepeno dok skroluješ. Točkić klizi glatko (≈96 px po zupcu, sa
  usporavanjem), a stigla sličica osvežava samo svoju pločicu umesto cele mreže.
* **Merenje brzine na tvom računaru:**
  * `SLINTCOMMANDER_TIMING=1 wavefiles ~/neki/veliki/folder` u terminalu ispisuje koliko je trajalo
    otvaranje svakog foldera (`[timing] listed and shown 100000 items in 254 ms`).
  * `cargo run --release -p fm-core --example bench -- /tmp/big` napravi folder od 100.000 fajlova (ako ga nema)
    i meri otvaranje, sortiranje, filter, Ctrl+A, slanje 20.000 fajlova u kantu i pražnjenje kante.
    Pokreni ga sa `HOME=/tmp/neki-test-home`, da kanta za test ne bude tvoja prava.
  * Izmereno ovde (virtuelna mašina, 2 jezgra, softversko crtanje): 100.000 fajlova otvoreno i prikazano za
    0,25–0,35 s (prvi, „hladni“ put oko 2 s), ceo program 55–62 MB RAM; sort 48–72 ms, filter 3 ms, Ctrl+A 54 ms;
    folder od 20.000 fajlova u kantu 6 ms, 2.000 pojedinačnih fajlova 90 ms, pražnjenje kante (22.000) 135 ms.

## Wayland

Program radi **nativno na Waylandu** (nije preko XWaylanda): Slint → winit sa Wayland podrškom, a na X11 isti
program radi preko X11. Isprobano pod **labwc** (headless):

* prozor se otvara kao pravi Wayland klijent (`xdg_toplevel`, `app_id = wavefiles`, naslov „WaveFiles“);
  ime `.desktop` fajla je isto, pa panel/WM nađu ikonu i pravila (`<windowRule identifier="wavefiles">` u labwc);
* **dekoracije:** traži ih od compositora (xdg-decoration). labwc/KDE/sway crtaju svoju traku; GNOME (koji to ne
  radi) dobija traku koju crta sam winit. `--frameless` je za tvoj WM bez trake;
* **frakciono skaliranje** (125 %, 150 % …) preko `wp_fractional_scale`: tekst se crta u punoj rezoluciji, nije mutan;
* miš, tastatura, desni klik, točkić i oblik kursora (`wp_cursor_shape`) rade;
* **clipboard:** Copy as path i Copy rade nativno; uz `wl-clipboard` (`wl-copy`) tekst ostaje i kad zatvoriš program;
* GL crtanje (femtovg preko EGL) i softversko crtanje (`SLINT_BACKEND=winit-software`) oba rade.

Na Waylandu i X11 ispusti lokalne fajlove iz druge aplikacije iznad označenog panela.
Kopiraju se u otvoreni direktorijum panela, čak i ako je kursor iznad reda podfoldera. Na X11 aplikacija koristi XDND za kopiranje lokalnih fajlova. Winit pri prijemu razrješava simboličke linkove.

(Ispravljeno: `app_id` se ranije nije postavljao — poziv je išao pre nego što je Slint napravio svoj kontekst, pa je
tiho odbijen. Sada ga postavlja kako treba i na Waylandu i na X11, `WM_CLASS = slintcommander`.)

## Roadmap (sledeći koraci)

Ceo plan sa težinom i bitnošću svakog koraka je u Sheet-u „WaveFiles — plan razvoja“. Ukratko:

1. **Stabilnost:** dve nedelje svakodnevne upotrebe, test na pravom Waylandu/X11 i GL rendereru, pravi USB i
   telefon, `ARCHITECTURE.md`, razbijanje `ui.rs` na module.
2. **Glavni FM:** copy/paste i drag & drop sa drugim aplikacijama, sličice za video/PDF, automatsko čišćenje keša,
   zoom, red poslova, srpski prevod.
3. **Dual-pane snaga:** poređenje i sinhronizacija foldera, custom actions, prečice, viewer, izbor kolona.
4. **Mreža i pretraga** — ručna provera indeksa i izmene arhiva.
5. **Objavljivanje:** CI, AUR paket, `cargo fmt`.

## Pristupačnost

WaveFiles izlaže čitačima ekrana nazive fajlova, stanje izbora, položaj u listi,
stavke menija i nazive kontrola. Za proveru uz pokrenutu Orcu koristi strelice
za promenu reda, Tab za drugi panel, Shift+F10 za meni i F2 za preimenovanje.
Proveri da li se čuju naziv fajla, promena stavke menija i naziv polja za unos.
Pritisni Esc za izlaz bez izmene. Automatski test proverava podatke iz Slinta.
Govor preko AT-SPI zahteva zasebnu proveru u grafičkoj sesiji.

## Red prenosa

Kopiranja i premeštanja izvršavaju se redom. Dodaj novi prenos preko panela,
prevlačenjem ili lepljenjem fajlova. Red iznad statusne trake prikazuje odredišta.
**Cancel** uklanja pojedinačni posao iz reda. **Pause / Resume** zaustavlja ili
nastavlja aktivni prenos na sledećoj kontrolnoj tački. Dok je pauziran, ostali čekaju.
**×** otkazuje aktivni posao, uključujući pauziran. Već završeni fajlovi ostaju.
Program proverava sukobe imena kada posao dođe na red.

## Prikaz po folderu

WaveFiles pamti izabrani prikaz, kolonu i smer sortiranja za svaki folder.
Izbor važi za oba panela i tabove. Za foldere bez sačuvanog izbora koristi se
prikaz iz Settings → Views i sortiranje po imenu. Promene u rezultatima pretrage
ne menjaju izbor za folder. Pri normalnom izlasku program upisuje putanje i izbore
u `~/.config/slintcommander/folder-views.dat`. Za resetovanje zatvori sve prozore
i ukloni taj fajl.

## Zumiranje

U prikazima **Icons**, **Thumbnails** i **Gallery** drži **Ctrl** i pomeraj točkić miša.
Nagore povećava pločice, nadole ih smanjuje. Oba panela koriste istu veličinu i pamte je
posle zatvaranja. Za povratak na početnu veličinu postavi **Settings → Gallery & thumbnails → Tile width** na **112** (opseg 80–224 px).

Za ceo prozor otvori **Settings → Appearance → Interface scale** i upiši procenat od 80 do 150.
Pritisni **Save**. Vrednost 100 prati sistemsku razmeru monitora.

## Settings (Ctrl+,)

Prozor sa kategorijama levo (po uzoru na Nemo i nova Windows podešavanja); ništa se ne menja dok ne pritisneš Save.

* **Appearance:** tema, ikone, sidebar (vučenje ivice, širina), sakrivanje trake tabova dok je tab samo jedan.
* **Views:** početni prikaz, dva panela, skriveni fajlovi, vraćanje tabova; **format datuma**
  (2026-12-09 08:36 / 09.12.2026. 08:36 / 09/12/2026 / 12/09/2026 8:36 AM) i **jedinice veličine** (KiB, kB ili KB kao Windows).
* **Behavior:** pitanje pre slanja u kantu, pitanje „copy or move?“ pri prevlačenju.
* **Gallery & thumbnails:** lista foldera Galerije (Add, Add the open folder, Remove), sličice u Icons/Thumbnails
  uključene/isključene, najveća slika za sličicu, veličina keša i **Clear**.
* **Programs:** terminal i arhiver (i sopstvene komande).
* **About:** verzija, folder podešavanja (**Open** ga otvara u novom tabu), crash log, **Reset** na podrazumevano.

## Šta je proveravano, a šta nije

Prethodna verzija je provjerena kroz 137 testova (logika, parseri, fuzz, trash/undo round-trip na pravom freedesktop smeću, kursor/selekcija) i ručno kroz
**Xvfb + software renderer** sa simuliranim tasterima/klikovima: kopiranje, premeštanje, undo, mkdir, rename dijalog,
trash, trajno brisanje, tabovi, path edit, filter, grid, sort, single/dual, preview teksta i slike, 100.000 fajlova, "Otvori sa" (stvarna aplikacija se pokreće sa tačnom putanjom), thumbnail-i,
drag & drop (kopija sa Ctrl, premeštanje na folder/tab/panel, više stavki odjednom, undo), svetla tema.
**Nije testirano:** pravi `udisksctl`/`gio` i stvaran telefon (mount/unmount/MTP su proveravani sa lažnim alatima iste
izlazne forme + parseri na stvarnom `lsblk` izlazu), drag & drop na pravom Waylandu (u Xvfb-u radi), pravi Wayland/tvoj WM, GL renderer (femtovg), HiDPI, mount tačke sa mrežnim FS-om,
middle-click zatvaranje taba (ožičeno, bez testa).

## Poređenje foldera (0.4.0)

Otvori oba panela tasterom **F6** i izaberi foldere. Pritisni **Ctrl+Shift+M**
ili izaberi **Uporedi foldere…** iz menija na desni klik. Pregled prikazuje
na kojoj strani stavka postoji ili je novija, kao i razlike u tipu i veličini.
Zatvori ga pomoću **Esc**. Fajlovi i selekcija ostaju nepromenjeni.

Poređenje koristi učitane liste. Po potrebi prvo osveži svaki panel sa **Ctrl+R**.
Ukloni filtere, proširi grupe i uskladi prikaz skrivenih fajlova u oba panela.
Nazivi razlikuju velika i mala slova. Vreme izmene se poredi u sekundama.
Sadržaj fajlova i podfoldera se ne čita. Istoimeni linkovi i posebni fajlovi
ostaju neprovereni. Isti podaci o fajlovima ne garantuju isti sadržaj.

## Sinhronizacija foldera (0.4.0-2)

Otvori dva odvojena foldera u panelima (**F6**). Pritisni **Ctrl+Shift+S** ili
desnim klikom izaberi **Sinhronizuj foldere…**. Izaberi oba smera, levo ka desnom
ili desno ka levom. Program pregleda podfoldere i prikazuje smer i naziv svake
planirane promene. **Esc** zatvara pregled bez upisa. Klikni **Primeni promene**
ili pritisni **Ctrl+Enter** za potvrdu.

- Kopiraju se fajlovi i folderi koji nedostaju. Noviji fajl može zameniti stariji.
  Jednosmerni prenos zadržava novije fajlove i dodatne stavke na odredištu.
  Brisanje se ne prenosi. U oba smera obrisani fajl može se ponovo pojaviti.
- Prikaz skrivenih stavki mora biti isti u oba panela. Kada su skrivene, izostavljaju
  se i unutar podfoldera. Linkovi, posebni fajlovi i sukobi tipova se preskaču.
- Pri istom vremenu izmene različit sadržaj se označava kao konflikt. Provera
  sadržaja velikih fajlova može potrajati, posebno na mrežnim diskovima.
- Program ponovo proverava plan pre upisa. Ako se plan promenio, pokreni novi
  pregled. Tokom rada možeš pauzirati ili otkazati prenos. Već završene promene
  ostaju na disku. **Ctrl+Z** opoziva upisane promene ako su i dalje neizmenjene.
  Zamenjene verzije se čuvaju u kanti.

### Ugrađeni preglednik (K28)

Izaberi fajl pa pritisni **Ctrl+F3** ili u paleti komandi izaberi **Preglednik fajlova**.
Prozor je samo za čitanje. Strelice na dnu menjaju stranicu ili vode na početak i kraj.
Tekst se čita u stranicama od 4 KiB, HEX u stranicama od 512 bajtova.
Pretraga traži tačan UTF-8 tekst (do 4096 bajtova), razlikuje velika i mala slova
i nastavlja od početka kad stigne do kraja. Rezultat je na početku tekstualnog prikaza.
Slike PNG, JPEG, GIF, WebP i BMP do 48 MiB koriste isti ograničeni pregled kao Space
(do 1280 piksela po dužoj strani).

### Polica (K30)

1. Označi fajlove ili foldere i pritisni **Ctrl+Shift+C** ili izaberi **Dodaj na policu** iz menija na desni klik.
2. Ponovi u drugim folderima, karticama ili drugom panelu. Svaka putanja se dodaje samo jednom.
3. Otvori odredišni folder u aktivnom panelu. Pritisni **Ctrl+Shift+V** ili klikni na **Kopiraj ovde**. Prenos ide u postojeći red za kopiranje. Ako se pojavi pitanje o sukobu imena, **Zadrži oba** čuva različite kopije.
4. Klikni na **Polica** pri dnu prozora da vidiš putanje. **Ukloni** skida jednu stavku, a **Očisti** prazni policu. Obe radnje čuvaju originale i ne menjaju već zakazane prenose.

Polica pamti putanje do zatvaranja programa. Posle kopiranja ostaje dostupna za drugo odredište.
Ako je izvor premešten ili obrisan, ukloni staru putanju i po potrebi dodaj novu.
Običan **Ctrl+C** i **Ctrl+V** koriste zasebnu privremenu memoriju. Prečice police menjaju se u Podešavanjima.
