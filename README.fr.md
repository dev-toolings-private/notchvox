<img src="assets/logo.svg" width="96" alt="Logo de Notchvox">

# Notchvox

[English](README.md) · Français

Pour l'installer, dans PowerShell sous Windows 11 :

```powershell
irm https://github.com/dev-toolings-private/notchvox/releases/latest/download/get.ps1 | iex
```

Une petite île en haut de l'écran Windows, à la voix :

- **Dicter** : clique là où tu veux écrire (Orca, Claude Code, Slack…), appuie sur **Ctrl + Maj + Espace**, parle, puis réappuie. Le texte nettoyé est collé à cet endroit.
- **Demander** : appuie sur **Ctrl + Alt + M**, pose ta question, puis réappuie. La réponse arrive dans un petit panneau, sous l'île. Quand ce panneau est devant, Ctrl + Maj + Espace pose aussi une question.
- **Préparer** : devant ton agent de code, appuie sur **Ctrl + Alt + P** et dis ce que tu veux. Claude Code trouve les fichiers concernés, en lecture seule, et écrit un prompt court que tu relis, corriges et colles.

Un petit son te dit quand le micro écoute : parle à partir de là. **Échap** annule la dictée en cours, et **Alt + Maj + Z** recolle la dernière là où est ton curseur. Elle n'est gardée qu'en mémoire, jusqu'à la fermeture de Notchvox. Le son se coupe dans **Réglages → Barre**.

### Placer la barre

**Réglages → Barre** propose :

- **Île en haut** (au départ) : une languette noire collée au bord de l'écran. Elle s'ouvre quand la souris s'y arrête.
- **Île en bas** : la même, posée sur la barre des tâches.
- **Pilule** : une petite pilule sombre au milieu, juste au-dessus de la barre des tâches. Elle ne bouge pas, et ses barres sont blanches quand tu parles.
- **Flottante** : une capsule de verre, où tu veux.
- **Cachée** : rien à l'écran tant que tu ne dictes pas. Les raccourcis marchent toujours.

Fais glisser l'île pour la déplacer le long de son bord. Elle disparaît quand une app est en plein écran.

### Lancer avec Windows

**Réglages → Démarrage → Lancer avec Windows** ouvre Notchvox à chaque connexion à ta session. C'est l'exe lancé au moment du clic qui démarrera : active-le depuis la version que tu gardes, pas depuis `make dev`. Le Gestionnaire des tâches, onglet « Applications de démarrage », montre et coupe le même réglage.

### Envoyer le message

Dans **Réglages → Envoi**, choisis ce qui envoie un message dicté :

- **Au clic** : le texte s'écrit, puis un bouton « Envoyer » apparaît dans la barre.
- **À la voix** : finis par « envoie » après une petite pause. « Envoie » tout seul envoie ce qui est déjà écrit.
- **Direct** : Notchvox appuie sur Entrée dès que le texte est écrit.

Pendant que tu parles, la barre dit où ira le texte : « → Claude Code », « → terminal, sans Entrée » ou le nom de l'app. Si ce n'est pas le bon endroit, Échap annule.

Dans un terminal, Notchvox regarde d'abord si un agent y tourne (Claude Code, Codex, Grok, OpenCode). Dans Windows Terminal, il sait lequel de tes onglets est affiché. S'il n'en voit pas, il écrit sur une seule ligne et n'appuie pas sur Entrée de lui-même : une phrase dictée ne doit pas devenir une commande.

### Parler à un agent d'Orca

Dans le menu de la barre, **Écrire dans** liste les agents ouverts dans Orca, avec leur projet et leur serveur s'ils ne tournent pas sur ce PC. Choisis-en un : tes dictées s'écrivent directement chez lui, même si tu es dans une autre app. Elles y attendent que tu les envoies, sauf avec l'envoi « Direct ». Sur « L'app active », le texte va là où est ton curseur, comme toujours : c'est ce qu'il faut pour un agent ouvert ailleurs que dans Orca.

### Préparer une tâche

Un agent de code use une bonne part de son contexte à trouver les fichiers avant d'écrire une ligne. Avec **Ctrl + Alt + P**, un autre Claude Code le fait d'abord : il lit le projet de l'agent devant toi, puis écrit le but, les fichiers, les limites que tu as dites, comment vérifier, et ce que tu n'as pas précisé. Corrige le texte dans le panneau, puis clique sur **Coller** : rien n'est envoyé.

Le prompt est en anglais, quelle que soit la langue que tu parles, et écrit pour le modèle qui va le recevoir : Opus, Fable ou Sonnet, Sol, Astra, Terra ou Luna. Chacun a sa mise en forme et ses consignes, tirées du guide de son éditeur ; OpenAI n'en a pas pour Terra et Luna, les leurs suivent donc les tâches qu'il leur conseille. Notchvox propose un modèle Claude pour Claude Code et un modèle GPT pour Codex. Un clic suffit pour en changer, sans nouvelle recherche, et ton choix est retenu. `brief_language = "task"`, dans `config.toml`, garde la langue que tu as parlée.

Notchvox connaît le dossier de Claude Code dans un terminal, et celui des agents d'Orca sur ce PC. Sinon, il te le demande. Il lui faut Claude Code, connecté, et il utilise ton abonnement : environ 12 secondes avec Sonnet sur ce dépôt. `brief_model`, dans `config.toml`, change le modèle qui cherche. La tâche n'est gardée qu'en mémoire.

### Qui répond aux questions

« Automatique » prend le premier disponible, dans cet ordre :

1. **Claude Code**, **Codex**, **Grok** ou **OpenCode**, s'il est installé sur ce PC et connecté. Il répond avec ton compte : Notchvox ne voit ni mot de passe ni jeton. Connecte-toi une fois avec `claude auth login`, `codex login`, `grok login` ou `opencode auth login`.
2. **Ta clé API** Mistral, Groq ou OpenAI, la même que pour la dictée. Le fournisseur facture chaque question.
3. **Ton serveur**, avec Gemma, qui ne cherche pas sur le web. Il lui faut la route `/v1/chat/completions`.

La dictée n'a besoin d'aucun de ces assistants : une clé API ou ton serveur suffit.

Tu peux aussi maintenir le raccourci pendant que tu parles. Si l'un d'eux est déjà pris par un autre programme, Notchvox en choisit un autre : passe la souris sur la barre, puis sur un bouton, pour voir les tiens.

Pour dicter sans clavier, clique sur « Dicter », ou choisis un bouton de souris dans **Réglages → Raccourcis**. Un clic lance la dictée, et le texte s'écrit quand tu te tais pendant 1,5 seconde. Si Notchvox te coupe pendant que tu réfléchis, augmente `end_after_silence_ms`. Tu peux aussi garder le bouton de souris enfoncé pendant que tu parles.

La voix est transcrite puis nettoyée par un fournisseur dont tu as la clé API (Mistral, Groq ou OpenAI), ou par ton propre serveur avec Parakeet et Gemma.

## Installer

```powershell
irm https://github.com/dev-toolings-private/notchvox/releases/latest/download/get.ps1 | iex
```

Cette commande télécharge la [dernière version](https://github.com/dev-toolings-private/notchvox/releases/latest), contrôle son SHA-256 et met Notchvox dans `%LOCALAPPDATA%\Programs\Notchvox`, pour ton compte et sans droits d'administrateur, avec un raccourci dans le menu Démarrer. Puis elle le lance.

Quand une version plus récente sort, un bouton bleu **Mettre à jour** apparaît dans la fenêtre, et un point bleu sur la barre : un clic la télécharge, la contrôle et relance Notchvox. La 0.1.1 et les versions d'avant n'ont pas ce bouton : relance la commande ci-dessus.

Pour l'enlever en gardant tes réglages :

```powershell
powershell -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Programs\Notchvox\install.ps1" -Uninstall
```

Tu peux aussi télécharger l'archive toi-même, la décompresser et lancer le `install.ps1` qu'elle contient. Le programme n'est pas encore signé. Si Windows dit qu'il a protégé ton ordinateur, choisis « Informations complémentaires », puis « Exécuter quand même ».

## Le construire toi-même

```powershell
make dev
```

Pour le garder, installe-le pour ton compte, sans droits d'administrateur :

```powershell
make install
```

Cette commande construit la version release, la met dans `%LOCALAPPDATA%\Programs\Notchvox` avec un raccourci dans le menu Démarrer, puis la lance. `make uninstall` l'enlève et garde tes réglages.

Si Notchvox s'arrête tout seul, `%APPDATA%\notchvox\crash.log` dit quand, où dans le code et pourquoi ; la page Diagnostic montre le dernier plantage. Ce fichier reste sur ton PC.

Au premier lancement, une page d'accueil fait choisir qui transcrit ta voix, le micro, montre les raccourcis et propose un essai dans le Bloc-notes. `NOTCHVOX_DEMO=welcome` la rouvre. Sinon, choisis qui transcrit ta voix : passe la souris sur la barre, clique sur l'icône de réglages, puis sur « Transcription ». L'icône est aussi en haut de la conversation.

### Avec une clé API

Clique sur Mistral, Groq ou OpenAI et colle ta clé. Notchvox la vérifie, puis Windows la garde chiffrée dans ton gestionnaire d'identifiants ; elle n'est pas écrite dans un fichier. Pour l'effacer, rouvre ce champ et valide-le vide.

Tu peux aussi copier [.env.example](.env.example) en `.env`, y coller ta clé et relancer Notchvox depuis ce dossier. Ce fichier est exclu de git, mais la clé y est en clair ; il passe avant celle gardée par Windows.

Seule une clé donnée à Notchvox est utilisée : il ignore les variables d'environnement du PC, posées pour d'autres programmes. Avec plusieurs clés et aucun choix, l'ordre est Mistral, Groq, OpenAI.

### Avec ton serveur

Sans clé, Notchvox utilise un serveur de voix à toi, `notchvox-voice` (Parakeet et Gemma), qui tourne sur une machine avec un GPU. Ce serveur n'est pas encore publié ; ses routes sont listées dans [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Notchvox l'attend sur `http://127.0.0.1:8765` (`server_url` dans `config.toml`). S'il tourne sur une autre machine, transfère son port :

```powershell
ssh -N -L 8765:127.0.0.1:8765 ta-machine
```

S'il est allumé, il prend aussi le relais quand le fournisseur ne répond pas ou refuse la clé.

## Le panneau de conversation

Clique sur la bulle de l'île, ou sur l'icône de Notchvox près de l'horloge. Un clic droit sur l'icône propose aussi le diagnostic et de quitter Notchvox. Le panneau reste au-dessus des autres fenêtres : l'épingle, en haut, l'en empêche. Échap le ferme, la conversation est gardée. Il a trois pages :

- **Conversations** : tes questions et leurs réponses, celles de la barre comprises. Écris ta question (Maj + Entrée va à la ligne) ou clique sur le micro : elle part quand tu te tais. Le nom du modèle, près du micro, ouvre le curseur d'effort et l'éclair de vitesse ; là, clique sur le nom pour changer de modèle, ou d'assistant avec les logos du bas. Une petite clé marque les modèles facturés à la question. Avec une clé OpenAI, la liste est celle que ta clé ouvre. Demande « un schéma » et il est dessiné dans la réponse : passe la souris dessus pour l'ouvrir en grand, dans Notchvox. « Coller dans… » écrit la réponse dans l'app où tu étais, ou chez l'agent choisi dans « Écrire dans », sans l'envoyer.
- **Réglages**, en cinq pages : **Général** (la place de la barre, le son, le lancement avec Windows, la langue de l'app), **Voix** (qui transcrit, les clés, le micro et son test), **Assistant** (qui répond, son modèle, son effort), **Clavier et souris** (les raccourcis, le bouton de souris, l'envoi) et **Vie privée** (le contexte, les conversations gardées, les fichiers). En grand, la barre latérale les liste à la place des conversations ; en petit panneau, ce sont des onglets en haut.
- **Diagnostic** : où est passé le temps de la dernière dictée, ce qui a été entendu et écrit, et le journal. « Copier le diagnostic » n'emporte jamais ce que tu as dit. Tout est oublié à la fermeture de Notchvox.

Le bouton en haut à gauche, ou **Ctrl + B**, ouvre et ferme l'historique. « Chercher » y retrouve un mot dans toutes tes conversations. Tire un bord du panneau, ou double-clique en haut, pour l'agrandir : l'historique vient alors à côté.

L'éclair « Rapide » n'apparaît que pour les modèles qui l'ont. Il coûte plus : Claude le facture en plus de l'abonnement, sur des crédits à activer dans ton compte ; Codex use ton quota plus vite. Le panneau et la barre reviennent là où tu les as laissés.

`make debug` lance Notchvox avec la page Diagnostic ouverte et garde le dernier enregistrement, pour l'écouter.

## Réglages

Dans `%APPDATA%\notchvox\` :

- `config.toml` : copie de [config.example.toml](config.example.toml), où tout est facultatif. Relance Notchvox après un changement.
- `dictionary.txt` : un mot par ligne, ou `entendu -> écrit`. Relu toutes les 20 secondes. S'il existe, il remplace le dictionnaire du serveur.

### Le micro

Passe la souris sur la barre et clique sur l'icône de réglages, puis sur « Micro ». Les barres bleues marquent ton choix. Sur « Automatique », Notchvox prend un micro USB dès qu'il est branché, sans relancer l'app, et revient à celui de Windows quand il ne l'est plus.

Avec le micro d'un casque Bluetooth, Windows passe ses écouteurs en qualité téléphone tant que le micro est ouvert. Notchvox le ferme donc dès la fin de chaque phrase. L'ouvrir prend une à trois secondes : attends que « Le micro démarre… » disparaisse avant de parler. Un micro USB n'a aucun de ces deux défauts.

Pour enchaîner les phrases sans attendre, **Réglages → Micro → Garder le micro ouvert** le laisse ouvert 15 secondes, une minute, ou toujours. Les barres de Notchvox restent bleues tant qu'il l'est, et le son de tes écouteurs reste étouffé pendant ce temps.

Si Windows change la sortie audio au moment où le micro s'ouvre ou se ferme, Notchvox remet celle d'avant. Il ne peut rien quand les écouteurs se déconnectent du PC.

## Ce qui sort de la machine

| Quoi | Avec une clé API | Avec ton serveur |
|---|---|---|
| Voix et texte dicté | le fournisseur choisi | ta machine |
| Nom de l'app active | le fournisseur | ta machine |
| Titre de la fenêtre et texte autour du curseur | jamais envoyés | ta machine |
| Questions (le texte, et le début de la conversation si tu changes d'assistant) | celui qui répond : il peut chercher sur le web, mais ne voit ni tes fichiers ni tes commandes | pareil, ou ta machine si c'est ton serveur qui répond |
| Tâches préparées | ce que tu as dit, et les fichiers du dossier que Claude Code lit pour ça, partent chez Anthropic. Il n'a pas le web, ne lance aucune commande, et saute les endroits habituels des secrets (`.env`, clés, identifiants) | pareil |

Notchvox, une fois installé, demande aussi à GitHub une fois par jour si une version plus récente est sortie. Cette demande ne dit rien de toi ; **Réglages → Vie privée** permet de la couper.

Les conversations sont gardées sur ce PC, dans `%APPDATA%\notchvox\conversations.db` (SQLite, non chiffré). **Réglages → Vie privée** permet de ne plus garder les nouvelles ou de tout effacer ; la corbeille de la liste en efface une. Les dictées ne sont jamais gardées.

L'assistant garde aussi sa propre copie, que Notchvox n'efface pas : Claude Code, Codex, Grok et OpenCode dans leur dossier sur ce PC, et chaque fournisseur selon ses règles.

Un enregistrement où personne ne parle n'est envoyé nulle part. Sans clé ni serveur, la voix des questions passe par la reconnaissance en ligne de Windows.

Le menu de la barre dit qui transcrit et qui répond. Pendant la transcription, la barre affiche le nom du fournisseur ; avec ton serveur, elle n'en affiche aucun.

## Tester

```powershell
cargo test
```

Le fonctionnement est décrit dans [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Les changements de chaque version sont dans [CHANGELOG.md](CHANGELOG.md), en anglais.

## Licence et marques

Notchvox est sous [licence MIT](LICENSE). Le code tiers et ses licences sont listés dans [NOTICE.md](NOTICE.md).

Notchvox est un projet indépendant. Il n'est ni affilié à Anthropic, OpenAI, xAI, Mistral AI, Groq, Microsoft, ni aux auteurs d'OpenCode et d'Orca, ni soutenu par eux. Claude, Claude Code, Codex, ChatGPT, Grok, OpenCode et Orca sont des noms ou des marques de leurs propriétaires. Notchvox lance leurs outils tels que tu les as installés, avec ton propre compte : leurs conditions d'utilisation s'appliquent à toi.
