# Spec - Bouton bleu de mise à jour

- **Slug:** update-button
- **Date:** 2026-12-22
- **Status:** Approved (2026-12-22)

## Context

Depuis la 0.1.1, Notchvox est public et s'installe en une ligne de PowerShell. Rien ne dit
ensuite qu'une version plus récente existe : il faut y penser et relancer la commande.

Le modèle est Grok Bot : un petit bouton bleu en bas de la barre latérale, avec un nuage et
une flèche, qui n'apparaît que s'il y a quelque chose à installer.

Par ailleurs, une clé API ne se saisit que dans **Réglages → Voix**, alors qu'elle sert
aussi à répondre aux questions. On ne la trouve pas depuis **Réglages → Assistant**.

## User stories

- **US-1** - En tant qu'utilisateur, je veux voir qu'une nouvelle version existe, sans la chercher.
- **US-2** - En tant qu'utilisateur, je veux l'installer d'un clic et retrouver Notchvox tel que je l'ai laissé.
- **US-3** - En tant qu'utilisateur, je veux pouvoir refuser que Notchvox cherche des mises à jour.
- **US-4** - En tant qu'utilisateur, je veux saisir ma clé API là où je choisis qui répond.

## User flow

```mermaid
flowchart TD
    start(["Notchvox démarre, puis une fois par jour"]) --> allowed{"Recherche permise ?"}
    allowed -- "non (AC-3.1)" --> quiet["Rien n'est envoyé"]
    allowed -- "oui" --> ask{"Version plus récente sur GitHub ?"}
    ask -- "non, ou hors ligne (AC-1.2, AC-1.3)" --> none["Aucun bouton"]
    ask -- "oui (AC-1.1)" --> blue["Bouton bleu Mettre à jour + point bleu sur la barre"]
    blue --> click["Clic"]
    click --> busy{"Dictée ou réponse en cours ?"}
    busy -- "oui (AC-2.2)" --> wait["Attend la fin"]
    wait --> load
    busy -- "non" --> load["Téléchargement, avec le pourcentage"]
    load --> check{"SHA-256 correct ?"}
    check -- "oui (AC-2.1)" --> done["Installe et relance la nouvelle version"]
    check -- "non, ou coupure (AC-2.3)" --> error["Message, bouton Réessayer, version actuelle intacte"]
```

## Acceptance criteria

### US-1 - Voir

- **AC-1.1** - Une version plus récente est publiée
  - Given Notchvox 0.1.2 est installé et la 0.1.3 est publiée
  - When Notchvox démarre, ou un jour a passé
  - Then un bouton bleu « Mettre à jour » apparaît en bas de la barre latérale de la fenêtre, et un point bleu sur la barre
- **AC-1.2** - Déjà à jour
  - Given la version installée est la dernière, ou plus récente
  - When Notchvox cherche
  - Then aucun bouton ni point n'apparaît
- **AC-1.3** - Hors ligne, ou GitHub ne répond pas
  - Given pas de réseau
  - When Notchvox cherche tout seul
  - Then il n'affiche rien et réessaie plus tard

### US-2 - Installer

- **AC-2.1** - Un clic suffit
  - Given le bouton bleu est là
  - When je clique
  - Then il montre le pourcentage, vérifie le SHA-256 donné par GitHub, installe, et la nouvelle version s'ouvre avec mes réglages, mes clés et mes conversations
- **AC-2.2** - Je suis en train de parler
  - Given une dictée ou une réponse est en cours
  - When la mise à jour est prête
  - Then Notchvox attend la fin avant de se relancer
- **AC-2.3** - Le téléchargement échoue, ou le fichier n'est pas le bon
  - Given une coupure, ou un SHA-256 différent
  - When je clique
  - Then rien n'est installé, la version actuelle continue, et un message propose de réessayer
- **AC-2.4** - Notchvox lancé depuis les sources
  - Given le programme n'est pas dans le dossier d'installation
  - When une version plus récente existe
  - Then aucun bouton n'apparaît : il ne remplace pas une version de développement

### US-3 - Refuser

- **AC-3.1** - Réglages → Vie privée → « Chercher les mises à jour »
  - Given l'interrupteur est coupé
  - When Notchvox démarre
  - Then il n'appelle pas GitHub
- **AC-3.2** - Les documents disent vrai
  - Given README et SECURITY.md disent aujourd'hui « no update check »
  - When la fonction est livrée
  - Then ils disent ce qui est envoyé : une demande à GitHub, sans identifiant ni donnée personnelle dans la demande ; GitHub voit l'adresse IP, comme pour toute visite

### US-4 - Clé API

- **AC-4.1** - Saisir une clé dans Réglages → Assistant
  - Given aucune clé n'est enregistrée
  - When j'ouvre Réglages → Assistant
  - Then je peux coller une clé Mistral, Groq ou OpenAI, vérifiée puis gardée comme dans Réglages → Voix
- **AC-4.2** - Clé refusée
  - Given une clé fausse
  - When je valide
  - Then la raison s'affiche et rien n'est enregistré

## Out of scope

- Installer sans clic, en arrière-plan.
- Revenir à une version précédente depuis l'application.
- La signature du programme (voir le dossier SignPath).

## Assumptions

- La recherche est **active par défaut** : sans elle, presque personne ne verrait le bouton.
- Le bouton est bleu Apple (`#0071E3`, celui de son site : le texte blanc y reste lisible, contraste 4,7), en forme de pilule. Le point de la barre est `#0A84FF`, plus clair, sur fond sombre.
- La 0.1.1 déjà installée n'a pas ce bouton : il faudra passer à la 0.1.2 avec la commande PowerShell, une dernière fois.

## Open questions

- [x] Recherche active par défaut : oui (validé le 2026-12-22)
