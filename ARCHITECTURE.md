# WaveFiles 0.2.0

## Tok događaja

Slint komponente u `crates/ui/ui` šalju akcije u `Ui`. Samo nit interfejsa mijenja modele.
`crates/ui/src/ui.rs` povezuje module iz direktorijuma `ui/` sa stanjem panela i tabova.

| Modul | Odgovornost |
| --- | --- |
| navigation, tabs, listing | Putanje, odabir taba i prihvatanje rezultata čitanja |
| sidebar, watch | Uređaji, prečice i obavještenja o promjenama |
| operations, dialogs | Konflikti, prenos, otkazivanje, Undo i dijalozi |
| properties, settings | Svojstva stavki i podešavanja |
| menus, integration | Meniji, spoljni programi i integracija sa desktopom |

## Čitanje

U `crates/core/src` modul `loader` ograničava broj aktivnih čitanja na 16.
Tab povezuje odgovor sa generacijom zahtjeva. Kad istekne čekanje mrežnog
foldera, kasni rezultat se odbacuje. Blokiran sistemski poziv može i dalje držati radnu nit.

## Izmjene podataka

`jobs` pokreće posao i javlja napredak i ishod. `ops` izvršava operaciju.
Kod prenosa između fajl sistema `ops/transfer` poredi stablo izvora prije i poslije kopiranja,
provjerava tipove i veličine kopija te ponovo provjerava svaku stavku prije uklanjanja.
Direktorijum se uklanja samo ako je prazan. Ovo ne zaključava fajlove i ne poredi kontrolne sume.

`ops/history` provjerava identitet stavki prije Undo i pamti preostale korake poslije greške.
Istorija je u memoriji. Poslije pada programa ili prekida napajanja provjeri oba foldera,
skrivene stavke `.slint-stage-*` i kantu prije ponavljanja prenosa.
