<img src="assets/logo.svg" width="96" alt="Logo de Murmure">

# Murmure

Une petite île en haut de l'écran Windows, à la voix :

- **Dicter** : clique là où tu veux écrire (Orca, Claude Code, Slack…), appuie sur **Ctrl + Maj + Espace**, parle, puis réappuie. Le texte nettoyé est collé à cet endroit.
- **Demander** : appuie sur **Ctrl + Alt + M**, pose ta question, puis réappuie. La réponse arrive dans un petit panneau, sous l'île. Quand ce panneau est devant, Ctrl + Maj + Espace pose aussi une question.

### Placer la barre

**Réglages → Barre** propose :

- **Île en haut** (au départ) : une languette noire collée au bord de l'écran. Elle s'ouvre quand la souris s'y arrête.
- **Île en bas** : la même, posée sur la barre des tâches.
- **Flottante** : une capsule de verre, où tu veux.
- **Cachée** : rien à l'écran tant que tu ne dictes pas. Les raccourcis marchent toujours.

Fais glisser l'île pour la déplacer le long de son bord. Elle disparaît quand une app est en plein écran.

### Envoyer le message

Dans **Réglages → Envoi**, choisis ce qui envoie un message dicté :

- **Au clic** : le texte s'écrit, puis un bouton « Envoyer » apparaît dans la barre.
- **À la voix** : finis par « envoie » après une petite pause. « Envoie » tout seul envoie ce qui est déjà écrit.
- **Direct** : Murmure appuie sur Entrée dès que le texte est écrit.

Dans un terminal, Murmure regarde d'abord si un agent y tourne (Claude Code, Codex, Grok, OpenCode). S'il n'en voit pas, il écrit sur une seule ligne et n'appuie pas sur Entrée de lui-même : une phrase dictée ne doit pas devenir une commande.

### Parler à un agent d'Orca

Dans le menu de la barre, **Écrire dans** liste les agents qui tournent dans Orca avec leur projet, sur ce PC et sur tes serveurs reliés. Choisis-en un : tes dictées vont droit à lui, même si tu es dans une autre app. Sur « L'app active », le texte va là où est ton curseur, comme toujours.

### Qui répond aux questions

« Automatique » prend le premier disponible, dans cet ordre :

1. **Claude Code**, **Codex**, **Grok** ou **OpenCode**, s'il est installé sur ce PC et connecté. Il répond avec ton compte : Murmure ne voit ni mot de passe ni jeton. Connecte-toi une fois avec `claude auth login`, `codex login`, `grok login` ou `opencode auth login`.
2. **Ta clé API** Mistral, Groq ou OpenAI, la même que pour la dictée. Le fournisseur facture chaque question.
3. **Ton serveur**, avec Gemma, qui ne cherche pas sur le web. Il lui faut une version de `murmure-voice` qui a la route `/v1/chat/completions`.

La dictée n'a besoin d'aucun de ces assistants : une clé API ou ton serveur suffit.

Tu peux aussi maintenir le raccourci pendant que tu parles. Si l'un d'eux est déjà pris par un autre programme, Murmure en choisit un autre : passe la souris sur la barre, puis sur un bouton, pour voir les tiens.

Pour dicter sans clavier, clique sur « Dicter », ou choisis un bouton de souris dans **Réglages → Raccourcis**. Un clic lance la dictée, et le texte s'écrit quand tu te tais pendant 1,5 seconde. Si Murmure te coupe pendant que tu réfléchis, augmente `end_after_silence_ms`. Tu peux aussi garder le bouton de souris enfoncé pendant que tu parles.

La voix est transcrite puis nettoyée par un fournisseur dont tu as la clé API (Mistral, Groq ou OpenAI), ou par ton propre serveur avec Parakeet et Gemma.

## Démarrer

```powershell
make dev
```

Puis choisis qui transcrit ta voix : passe la souris sur la barre, clique sur l'icône de réglages, puis sur « Transcription ». L'icône est aussi en haut de la conversation.

### Avec une clé API

Clique sur Mistral, Groq ou OpenAI et colle ta clé. Murmure la vérifie, puis Windows la garde chiffrée dans ton gestionnaire d'identifiants ; elle n'est pas écrite dans un fichier. Pour l'effacer, rouvre ce champ et valide-le vide.

Tu peux aussi copier [.env.example](.env.example) en `.env`, y coller ta clé et relancer Murmure depuis ce dossier. Ce fichier est exclu de git, mais la clé y est en clair ; il passe avant celle gardée par Windows.

Seule une clé donnée à Murmure est utilisée : il ignore les variables d'environnement du PC, posées pour d'autres programmes. Avec plusieurs clés et aucun choix, l'ordre est Mistral, Groq, OpenAI.

### Avec ton serveur

Sans clé, Murmure utilise [murmure-voice](https://github.com/dev-toolings-private/murmure-voice), qui tourne sur la machine du GPU. Transfère son port, **8765** :

```powershell
ssh -N -L 8765:127.0.0.1:8765 dev
```

S'il est allumé, il prend aussi le relais quand le fournisseur ne répond pas ou refuse la clé.

## Le panneau de conversation

Clique sur la bulle de l'île, ou sur l'icône de Murmure près de l'horloge. Un clic droit sur l'icône propose aussi le diagnostic et de quitter Murmure. Le panneau reste au-dessus des autres fenêtres : l'épingle, en haut, l'en empêche. Échap le ferme, la conversation est gardée. Il a trois pages :

- **Conversations** : tes questions et leurs réponses, celles de la barre comprises. Écris ta question (Maj + Entrée va à la ligne) ou clique sur le micro : elle part quand tu te tais. Le nom du modèle, près du micro, ouvre le curseur d'effort et l'éclair de vitesse ; là, clique sur le nom pour changer de modèle, ou d'assistant avec les logos du bas. Une petite clé marque les modèles facturés à la question. Avec une clé OpenAI, la liste est celle que ta clé ouvre. Demande « un schéma » et il est dessiné dans la réponse : passe la souris dessus pour l'ouvrir en grand, dans Murmure. « Coller dans… » écrit la réponse dans l'app où tu étais, ou chez l'agent choisi dans « Écrire dans », sans l'envoyer.
- **Réglages** : la place de la barre, le micro et son test, la transcription et les clés, la vie privée, les raccourcis, la langue de l'app (français ou anglais, celle de Windows au départ), les fichiers.
- **Diagnostic** : où est passé le temps de la dernière dictée, ce qui a été entendu et écrit, et le journal. « Copier le diagnostic » n'emporte jamais ce que tu as dit. Tout est oublié à la fermeture de Murmure.

Le bouton en haut à gauche, ou **Ctrl + B**, ouvre et ferme l'historique. « Chercher » y retrouve un mot dans toutes tes conversations. Tire un bord du panneau, ou double-clique en haut, pour l'agrandir : l'historique vient alors à côté.

L'éclair « Rapide » n'apparaît que pour les modèles qui l'ont. Il coûte plus : Claude le facture en plus de l'abonnement, sur des crédits à activer dans ton compte ; Codex use ton quota plus vite. Le panneau et la barre reviennent là où tu les as laissés.

`make debug` lance Murmure avec la page Diagnostic ouverte et garde le dernier enregistrement, pour l'écouter.

## Réglages

Dans `%APPDATA%\murmure\` :

- `config.toml` : copie de [config.example.toml](config.example.toml), où tout est facultatif. Relance Murmure après un changement.
- `dictionary.txt` : un mot par ligne, ou `entendu -> écrit`. Relu toutes les 20 secondes. S'il existe, il remplace le dictionnaire du serveur.

### Le micro

Passe la souris sur la barre et clique sur l'icône de réglages, puis sur « Micro ». Les barres bleues marquent ton choix. Sur « Automatique », Murmure prend un micro USB dès qu'il est branché, sans relancer l'app, et revient à celui de Windows quand il ne l'est plus.

Avec le micro d'un casque Bluetooth, Windows passe ses écouteurs en qualité téléphone tant que le micro est ouvert. Murmure le ferme donc dès la fin de chaque phrase. L'ouvrir prend une à trois secondes : attends que « Le micro démarre… » disparaisse avant de parler. Un micro USB n'a aucun de ces deux défauts.

Pour enchaîner les phrases sans attendre, **Réglages → Micro → Garder le micro ouvert** le laisse ouvert 15 secondes, une minute, ou toujours. Les barres de Murmure restent bleues tant qu'il l'est, et le son de tes écouteurs reste étouffé pendant ce temps.

Si Windows change la sortie audio au moment où le micro s'ouvre ou se ferme, Murmure remet celle d'avant. Il ne peut rien quand les écouteurs se déconnectent du PC.

## Ce qui sort de la machine

| Quoi | Avec une clé API | Avec ton serveur |
|---|---|---|
| Voix et texte dicté | le fournisseur choisi | ta machine |
| Nom de l'app active | le fournisseur | ta machine |
| Titre de la fenêtre et texte autour du curseur | jamais envoyés | ta machine |
| Questions (le texte, et le début de la conversation si tu changes d'assistant) | celui qui répond : il peut chercher sur le web, mais ne voit ni tes fichiers ni tes commandes | pareil, ou ta machine si c'est ton serveur qui répond |

Les conversations sont gardées sur ce PC, dans `%APPDATA%\murmure\conversations.db` (SQLite, non chiffré). **Réglages → Vie privée** permet de ne plus garder les nouvelles ou de tout effacer ; la corbeille de la liste en efface une. Les dictées ne sont jamais gardées.

L'assistant garde aussi sa propre copie, que Murmure n'efface pas : Claude Code, Codex, Grok et OpenCode dans leur dossier sur ce PC, et chaque fournisseur selon ses règles.

Un enregistrement où personne ne parle n'est envoyé nulle part. Sans clé ni serveur, la voix des questions passe par la reconnaissance en ligne de Windows.

Le menu de la barre dit qui transcrit et qui répond. Pendant la transcription, la barre affiche le nom du fournisseur ; avec ton serveur, elle n'en affiche aucun.

## Tester

```powershell
cargo test
```

Le fonctionnement est décrit dans [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
