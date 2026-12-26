# Istorija izmena za WaveFiles

Broj iza crtice označava izdanje Arch paketa. Starija izdanja do 0.4.0-3 nosila su ime SlintCommander.

## 0.5.1-1

* Premeštanje foldera između diskova prepoznaje promene broja tvrdih veza koje je napravio sam WaveFiles. Kopije na odredištu su zasebni fajlovi.
* Kopiranje novog foldera objavljuje konačno ime tek kad se celo stablo uspešno kopira. Spajanje sa postojećim folderom i dalje radi po stavkama.
* Uzastopna preimenovanja mogu se opozvati redom. Provera identiteta, veličine, vremena izmene i dozvola ostaje aktivna.
* Uređivanje ZIP i TAR arhiva izričito oslobađa bravu po završetku i nakon greške.
* Izveštaji o prenosima odmah oslobađaju bravu i kada paralelno startuje drugi proces.
* Opciona promenljiva WAVEFILES_SEEN_DAYS određuje koliko dana se čuvaju potvrđeni izveštaji. Podrazumevano ostaju sačuvani.

## 0.5.0-5

Dugme „Skloni upozorenje“ sklanja upozorenje za prikazane prenose. Izveštaji ostaju u istom folderu sa nastavkom .seen. Novi prekidi i dalje pokreću upozorenje.

## 0.5.0-4

Paket sada sadrži istoriju izmena u `/usr/share/doc/wavefiles/CHANGELOG.md`. Pri proveri paketa proverava se i da li je novo izdanje opisano. Aplikacija je ostala ista kao u 0.5.0-3.

## 0.5.0-3

U otvorene ZIP i TAR arhive možeš dodati fajlove i foldere prevlačenjem, tasterom F5 ili prečicom Ctrl+V. Izvorni fajlovi ostaju na mestu. Delete uklanja stavke iz arhive posle potvrde, bez mogućnosti poništavanja.

## 0.5.0-2

Ctrl+Shift+I pokreće pretragu po imenu pomoću indeksa ličnog foldera. Indeks možeš osvežiti iz dijaloga za pretragu.

## 0.5.0-1

Sačuvane SFTP i SMB veze dostupne su u bočnoj traci. Sistemski privezak ključeva može da čuva lozinke.

## 0.4.0-11

Prozor sa svojstvima prikazuje SHA-256 kontrolni zbir fajla i zauzeće prostora po podfolderima.

## 0.4.0-10

Polica omogućava da prikupiš stavke iz više foldera pre kopiranja. Ctrl+Shift+C dodaje stavke, a Ctrl+Shift+V ih kopira u trenutni folder.

## 0.4.0-9

U prikazu Detalji možeš izabrati kolone, promeniti njihov redosled i podesiti širinu.

## 0.4.0-8

Ctrl+F3 otvara preglednik za slike, tekst i heksadecimalni prikaz. Preglednik podržava pretragu sadržaja.

## 0.4.0-7

Razmak otvara brzi pregled koji podržava video, PDF, Markdown i spisak sadržaja arhive.

## 0.4.0-6

U odeljku Podešavanja → Prečice možeš promeniti kombinacije tastera. Program ih čuva u fajlu `keys.conf`.

## 0.4.0-5

Ctrl+Shift+P otvara paletu za pretragu i pokretanje komandi.

## 0.4.0-4

SlintCommander je promenio ime u WaveFiles. Komanda `slintcommander` i postojeća podešavanja, sesije i keš ostaju dostupni.

## 0.4.0-3

U podešavanjima programa možeš dodati sopstvene komande u meni na desni klik.

## 0.4.0-2

Ctrl+Shift+S otvara sinhronizaciju foldera iz dva panela.

## 0.4.0-1

Ctrl+Shift+M poredi foldere u levom i desnom panelu.

## 0.3.0-11

U podešavanjima izgleda možeš izabrati srpski jezik na latinici.

## 0.3.0-10

Čitači ekrana dobijaju nazive fajlova i kontrola, stanje izbora i položaj u listi.

## 0.3.0-9

Kopiranja i premeštanja sada se izvršavaju redom. Red prenosa vidi se iznad statusne trake.

## 0.3.0-8

Program pamti prikaz i sortiranje za svaki folder i koristi ih u oba panela.

## 0.3.0-7

Ctrl i točkić miša menjaju veličinu ikona i sličica, uključujući prikaz galerije.

## 0.3.0-6

Sličice prikazuju kadar i trajanje video-snimka kad su dostupni, kao i prvu stranu PDF dokumenta.

## 0.3.0-5

Ctrl+V u folderu omogućava čuvanje slike iz ostave kao PNG fajla ili teksta kao tekstualnog fajla.

## 0.3.0-4

Prevlačenje fajlova u druge aplikacije sada radi i na X11.

## 0.3.0-3

Tokom prevlačenja uz pokazivač se vidi ime fajla ili broj izabranih stavki u bojama aktivne teme.

## 0.3.0-2

Na Waylandu možeš prevući lokalne fajlove iz druge aplikacije u označeni panel.

## 0.3.0-1

Na Waylandu možeš prevući izabrane fajlove preko ivice prozora u drugu aplikaciju.

## 0.2.1-1

Pre kopiranja i premeštanja program čuva privatni izveštaj koji omogućava proveru prekinutih prenosa posle ponovnog pokretanja.

## 0.2.0-2

Ctrl+C i Ctrl+V omogućavaju razmenu lokalnih fajlova sa drugim aplikacijama na Waylandu.

## 0.2.0-1

Najstariji sačuvani paket sadrži upravljač fajlovima sa dva panela, karticama i prečicama za rad sa fajlovima.
