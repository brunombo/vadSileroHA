# vadSileroHA

Add-on Home Assistant qui détecte que des personnes parlent dans une pièce. Il écoute le micro USB (par exemple un ReSpeaker USB Mic Array), passe l'audio dans [Silero VAD](https://github.com/snakers4/silero-vad) et publie un capteur binaire `binary_sensor.parole_detectee`. Cas d'usage typique : alerter quand on parle dans la maison alors que l'alarme est armée en mode absent.

Le traitement est entièrement local. Aucun audio n'est enregistré ni envoyé : seul l'état `on`/`off` sort du conteneur.

## Fonctionnement

```
ReSpeaker USB ──► PulseAudio (Supervisor) ──► parec (16 kHz, mono, s16le)
    ──► Silero VAD : une probabilité de parole toutes les 32 ms
    ──► hystérésis : entrée en parole à `threshold`, sortie sous `threshold − 0,15`
        après `min_silence_ms` de silence
    ──► cumul de parole sur les `window_s` dernières secondes
    ──► `on` si cumul ≥ `min_speech_s`, `off` quand il redescend en dessous
    ──► POST http://supervisor/core/api/states/binary_sensor.parole_detectee
```

L'hystérésis reprend celle de `VADIterator` du projet Silero. Le cumul sur fenêtre glissante filtre les bruits brefs (porte, vaisselle, un mot isolé de la radio) : avec les réglages par défaut, il faut 4 secondes de parole sur 30 secondes pour passer à `on`. Le capteur repasse à `off` quand la parole sort de la fenêtre, soit environ `window_s` secondes après la fin de la conversation.

Le binaire est écrit en Rust. Il s'appuie sur le crate [`voice_activity_detector`](https://docs.rs/crate/voice_activity_detector/latest), qui embarque le modèle Silero VAD v5 au format ONNX et l'exécute avec ONNX Runtime.

## Prérequis

- Home Assistant OS ou Supervised, avec accès aux add-ons.
- Un micro reconnu par Home Assistant, par exemple un ReSpeaker USB Mic Array branché sur la machine.
- Architecture `aarch64` (Raspberry Pi 4 ou 5) ou `amd64`.
- Un accès internet pendant l'installation : la compilation télécharge les crates Rust et ONNX Runtime.

Cet add-on peut tourner en même temps qu'un autre add-on qui lit le même micro, comme un détecteur de mots-clés : PulseAudio accepte plusieurs flux d'enregistrement sur une même source.

Un micro relié en ESPHome (par exemple un ReSpeaker XVF3800 avec ESP32-S3) ne convient pas : son audio reste sur l'ESP32 et n'atteint Home Assistant que pendant une session d'assistant vocal.

## Installation dans Home Assistant

1. Ouvrir **Paramètres › Modules complémentaires › Boutique des modules complémentaires**. Selon la version, ces menus s'appellent « Applications ».
2. Menu **⋮** en haut à droite › **Dépôts**, ajouter l'URL `https://github.com/brunombo/vadSileroHA`, puis fermer.
3. Recharger la boutique (menu **⋮** › **Rechercher des mises à jour**), puis ouvrir **VAD Silero** dans la section du dépôt.
4. Cliquer sur **Installer**. La compilation Rust se fait sur la machine : comptez de 10 à 30 minutes sur un Raspberry Pi 5.
5. Onglet **Configuration** : dans la section **Audio**, choisir le ReSpeaker comme entrée. Ajuster les options si besoin (voir plus bas), puis enregistrer.
6. Onglet **Info** : activer **Démarrage au boot** et **Watchdog**, puis cliquer sur **Démarrer**.
7. Onglet **Journal** : vérifier les lignes `[vad] seuil …` puis `[vad] capture démarrée …`.
8. Dans **Outils de développement › États**, l'entité `binary_sensor.parole_detectee` apparaît avec l'état `off`. Parler quelques secondes devant le micro doit la faire passer à `on`.

Pour mettre à jour l'add-on après une modification du dépôt, augmenter `version` dans `vad_silero/config.yaml`, puis cliquer sur **Mettre à jour** dans Home Assistant.

## Options

| Option | Défaut | Rôle |
|---|---|---|
| `entity_id` | `binary_sensor.parole_detectee` | Entité publiée. |
| `threshold` | `0.5` | Probabilité Silero à partir de laquelle une trame est de la parole. Plus haut : moins de fausses alertes, plus de parole manquée. |
| `min_silence_ms` | `300` | Silence nécessaire pour clore un segment de parole. |
| `window_s` | `30` | Durée de la fenêtre glissante, en secondes. |
| `min_speech_s` | `4` | Parole cumulée dans la fenêtre pour passer à `on`. Doit être inférieure ou égale à `window_s`. |
| `device` | (vide) | Source PulseAudio à forcer. Laisser vide pour utiliser l'entrée choisie dans la section **Audio**. |
| `debug` | `false` | Écrit chaque seconde dans le journal la probabilité maximale et la parole cumulée, utile pour régler `threshold`. |

## Entité publiée

`binary_sensor.parole_detectee` porte `device_class: sound` et l'attribut `parole_cumulee_s`, qui donne la parole cumulée dans la fenêtre au moment de la publication.

L'entité est créée par l'API REST : elle n'a pas d'identifiant unique et ne se modifie pas depuis l'interface. Elle disparaît au redémarrage de Home Assistant. L'add-on la republie à chaque changement d'état et au moins toutes les 5 minutes.

## Exemple d'automatisation

Remplacer `alarm_control_panel.maison` et `media_player.salon` par vos entités. La condition `for` laisse une minute pour sortir après l'armement. La seconde condition ignore la parole quand un lecteur de la maison diffuse du son, y compris une annonce vocale.

```yaml
alias: "Alerte : parole détectée pendant l'absence"
mode: single
triggers:
  - trigger: state
    entity_id: binary_sensor.parole_detectee
    to: "on"
conditions:
  - condition: state
    entity_id: alarm_control_panel.maison
    state: armed_away
    for: "00:01:00"
  - condition: not
    conditions:
      - condition: state
        entity_id: media_player.salon
        state: playing
actions:
  - action: notify.email2
    data:
      title: "Alarme : parole détectée"
      message: >-
        Des voix ont été entendues pendant
        {{ state_attr('binary_sensor.parole_detectee', 'parole_cumulee_s') }} s
        sur les 30 dernières secondes.
```

## Réglage et fausses alertes

Silero détecte la parole, pas la présence : une télévision, une radio ou une enceinte connectée la déclenchent aussi. Les conditions d'automatisation sur les lecteurs multimédia sont donc la première protection. Ensuite :

- activer `debug` et observer la probabilité maximale dans le silence de la maison vide ; régler `threshold` nettement au-dessus ;
- augmenter `min_speech_s` si de courtes rafales déclenchent encore ;
- placer le micro loin des fenêtres et des murs mitoyens, car la parole venant de l'extérieur peut être captée.

## Dépannage

- **`SUPERVISOR_TOKEN absent`** : `homeassistant_api: true` manque dans `config.yaml`.
- **`lancement de parec`** ou aucune ligne `capture démarrée` : vérifier l'entrée choisie dans la section **Audio**, ou indiquer la source dans `device`.
- **`Home Assistant a répondu 400`** : `entity_id` invalide.
- **Échec de compilation lié à ONNX Runtime** : le crate `ort` télécharge un ONNX Runtime précompilé pour la cible. Si aucun binaire n'est proposé pour votre architecture, activer la fonctionnalité `load-dynamic` de `voice_activity_detector` et fournir `libonnxruntime.so` (archive `onnxruntime-linux-aarch64` des [releases d'ONNX Runtime](https://github.com/microsoft/onnxruntime/releases)), avec la variable `ORT_DYLIB_PATH` pointant vers ce fichier.

## Développement

Les modules `detector.rs` (logique de décision) et `ha.rs` (client HTTP) n'utilisent que la bibliothèque standard. Leurs tests se lancent sans dépendance :

```sh
cd vad_silero/src
rustc --edition 2021 --test detector.rs -o /tmp/t_det && /tmp/t_det
rustc --edition 2021 --test ha.rs -o /tmp/t_ha && /tmp/t_ha
```

Avec un accès à crates.io, `cargo test` dans `vad_silero/` lance les mêmes tests et compile le binaire complet.

Arborescence :

```
repository.yaml          déclaration du dépôt d'add-ons
vad_silero/
  config.yaml            métadonnées et options de l'add-on
  Dockerfile             compilation Rust puis image Debian minimale avec parec
  Cargo.toml
  src/main.rs            capture, inférence Silero, publication
  src/detector.rs        hystérésis et fenêtre glissante
  src/ha.rs              client HTTP vers l'API Home Assistant
```

## Crédits

- [Silero VAD](https://github.com/snakers4/silero-vad), licence MIT.
- [`voice_activity_detector`](https://docs.rs/crate/voice_activity_detector/latest), qui embarque le modèle et s'appuie sur le crate `ort` (ONNX Runtime).
