# Murmure

Une petite barre flottante pour Windows, à la voix :

- **Dicter** : clique là où tu veux écrire (Orca, Claude Code, Slack…), appuie sur **Ctrl + Maj + Espace**, parle, puis réappuie. Le texte nettoyé est collé à cet endroit.
- **Demander** : appuie sur **Ctrl + Alt + M**, pose ta question, puis réappuie. Claude répond dans la barre. Dans la fenêtre de Murmure, Ctrl + Maj + Espace pose aussi une question.

Tu peux aussi maintenir le raccourci pendant que tu parles. Si l'un d'eux est déjà pris par un autre programme, Murmure en choisit un autre : passe la souris sur la barre pour voir les tiens.

La dictée passe par ton propre serveur : Parakeet, puis un LLM local qui nettoie le texte.

## Démarrer

Murmure a besoin de son serveur vocal, qui tourne sur la machine du GPU : voir le dépôt privé [murmure-voice](https://github.com/dev-toolings-private/murmure-voice). Transfère son port, **8765**, et laisse ce terminal ouvert :

```powershell
ssh -N -L 8765:127.0.0.1:8765 dev
```

Pour ne plus y penser, ajoute cette ligne sous `Host dev` dans `~/.ssh/config` ; chaque `ssh dev` ouvrira le tunnel :

```text
LocalForward 8765 127.0.0.1:8765
```

Puis, dans ce dossier :

```powershell
make dev
```

## Réglages

Dans `%APPDATA%\murmure\` :

- `config.toml` : copie de [config.example.toml](config.example.toml), où tout est facultatif. Relance Murmure après un changement.
- `dictionary.txt` : un mot par ligne, ou `entendu -> écrit`. Relu toutes les 20 secondes. S'il existe, il remplace le dictionnaire du serveur.

### Le micro

Passe la souris sur la barre et clique sur l'icône de réglages pour choisir ton micro. Sur « Automatique », Murmure prend un micro USB dès qu'il est branché, sans relancer l'app, et revient à celui de Windows quand il ne l'est plus.

Avec le micro d'un casque Bluetooth, Windows passe ses écouteurs en qualité téléphone tant que le micro est ouvert. Murmure le ferme donc dès la fin de chaque phrase. L'ouvrir prend une à trois secondes : attends que « Le micro démarre… » disparaisse avant de parler. Un micro USB n'a aucun de ces deux défauts. `keep_mic_open = true` supprime l'attente d'un casque Bluetooth, mais son étouffé en permanence.

## Ce qui sort de la machine

| Quoi | Où |
|---|---|
| Voix dictée | ton serveur |
| Texte dicté | le LLM de ton serveur |
| Titre de la fenêtre et texte autour du curseur | le LLM de ton serveur. S'il utilisait un LLM cloud, seul le nom de l'app partirait |
| Questions (le texte) | Claude, par ton Claude Code : il peut chercher sur le web, mais ne voit ni tes fichiers ni tes commandes. Si ton serveur est éteint, la voix passe par la reconnaissance en ligne de Windows |

Pendant que tu parles, la barre indique qui transcrit : **Local** (ton serveur) ou **En ligne** (Windows).

## Tester

```powershell
cargo test
```

Le fonctionnement est décrit dans [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
