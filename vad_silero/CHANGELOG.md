# Changelog

## 0.1.1 - 2026-12-11

- Journal : à chaque changement d'état, ajout de l'heure UTC, de la probabilité maximale et de la probabilité moyenne sur la fenêtre, et de la durée de présence à la fin de parole.
- Le cumul affiché à la détection vaut toujours environ `min_speech_s` : il ne mesure pas la durée réelle de la parole. Les nouvelles valeurs servent à calibrer `threshold` après un faux positif.
- Aucun changement de comportement : réglages, capteur et logique de détection inchangés.

## 0.1.0 - 2026-12-10

- Première version : détection de parole avec Silero VAD, capteur binaire `binary_sensor.parole_detectee`.
