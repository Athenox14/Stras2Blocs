# Stras2Blocks

[![Build](https://github.com/Athenox14/Stras2Blocs/actions/workflows/build.yml/badge.svg)](https://github.com/Athenox14/Stras2Blocs/actions/workflows/build.yml)

Strasbourg en blocs Minecraft 1:1 : photomaillage 3D → `.schem`.

**Télécharger** : le `.exe` est disponible dans les [Releases](https://github.com/Athenox14/Stras2Blocs/releases) (ou comme artifact de la dernière exécution CI).
Une release est publiée automatiquement en poussant un tag `vX.Y.Z`.

Un seul .exe à fenêtre (WebView2), sans serveur réseau ni console. Tu colles des coordonnées « lat, lon », tu choisis un rayon, une rotation
et une atténuation des ombres ; il télécharge les tuiles du photomaillage 3D de l'Eurométropole (3d.strasbourg.eu), les convertit en blocs
Minecraft 1:1 avec les textures du jar Minecraft installé, et enregistre le `.schem` dans Téléchargements.

## Compiler (Windows)
Il faut le compilateur C++ de Visual Studio (« Développement Desktop en C++ ») : `meshopt` (compression des maillages du cache) est en C++.

    build.cmd

`build.cmd` ouvre l'environnement développeur de Visual Studio puis lance `cargo build --release`. Depuis un terminal ordinaire,
`cc-rs` ne trouve pas `cl.exe` avec les Visual Studio très récents ; dans un « Developer Command Prompt », `cargo build --release` suffit.
Résultat : `target\release\strasbourg-schem.exe` (autonome ; l'index des tuiles et l'interface sont embarqués).
Si une variable d'environnement `CC` pointe vers un autre compilateur (ex. `tcc` installé par Triton), `.cargo/config.toml` force `cl.exe`.

## Utiliser
Double-clic sur le .exe. Dossier de cache : `%LOCALAPPDATA%\StrasbourgSchem\cache`.
Options : `--jar FICHIER` (jar Minecraft), `--cache DIR`, `--mirror DIR` (archives déjà téléchargées), `--base-url URL`.
Mode sans interface : `strasbourg-schem.exe --headless --lat 48.5836 --lon 7.7455 --radius 150 [--angle DEG] [--shade 0..1] --out zone.schem`

## Cache des tuiles
Après chaque génération, chaque archive utilisée (OBJ + JPEG, ~22–28 Mo) est remplacée en arrière-plan par un **GLB compact**
(`PCxxxx.glb`, ~8–9 Mo) : géométrie quantifiée sur 14 bits et compressée en meshopt (`EXT_meshopt_compression`), textures en AVIF
(`EXT_texture_avif`, réglage `ravif` 80 ≈ « q65 » de libavif : PSNR 36–39 dB). L'archive n'est supprimée qu'après relecture complète
du GLB (nombre de triangles, emprise, taille et couleurs des textures) ; sinon elle est conservée. Les archives en cache déjà présentes
sont compactées la première fois qu'une génération les utilise. `zone.pts` (nuage de points de la dernière zone, quelques dizaines de Mo)
sert aux rotations instantanées et est réécrit à chaque génération.

## Notes
- Rayon 20–400 m, maximum 16 tuiles (les tuiles sont prises sur un rayon ×1,41 pour pouvoir tourner la zone sans rien retélécharger).
- Schématique Sponge v2 ; blocs de la version du jar Minecraft détecté (DataVersion 3465 déclarée) ; WorldEdit : `//schem load` puis `//paste`.
- Catalogue : blocs pleins du jar + escaliers et dalles ; « Détails des blocs » permet d'en retirer.
- Si le téléchargement échoue, télécharge le zip indiqué dans le journal et place-le dans le dossier de cache.
- Diagnostic : `%TEMP%\stras2blocks.log`, `crash.log` dans le dossier de cache, option cachée `--auto lat,lon,rayon[,angle]`.
