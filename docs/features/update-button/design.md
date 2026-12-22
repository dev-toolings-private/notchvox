# Technical Design - Bouton bleu de mise à jour

- **Slug:** update-button
- **Date:** 2026-12-22
- **Status:** Approved (validation de cette étape sautée à la demande de Kévin : « exec le tout »)
- **Spec:** [spec.md](spec.md)

## Impact analysis

| Area | Files | Change |
|------|-------|--------|
| Recherche, téléchargement, installation | `src/update.rs` | nouveau |
| Barre | `src/island.rs` | point bleu, ligne du menu, attente de la fin d'une dictée |
| Fenêtre | `src/window.rs` | bouton bleu, interrupteur, clés dans Assistant |
| Réglage | `src/config.rs`, `config.example.toml` | `updates = true` |
| Attente d'une réponse | `src/history.rs` | `is_waiting()` |
| Textes | `locales/fr.toml`, `locales/en.toml` | groupe `[update]`, clés |
| Dépendance | `Cargo.toml` | `sha2`, déjà lié au programme par une autre bibliothèque |
| Documents | READMEs, `SECURITY.md`, `CHANGELOG.md`, `docs/ARCHITECTURE.md` | « no update check » n'est plus vrai |

## Proposed solution

### Architecture

```mermaid
flowchart LR
    tick["Island::tick"] -->|"look_sometimes"| update["update.rs"]
    update -->|"GET releases/latest"| github["api.github.com"]
    update -->|"zip + SHA-256"| files["github.com, releases"]
    window["window.rs : bouton bleu"] -->|"start"| update
    menu["Menu de la barre"] -->|"start"| update
    update -->|"State"| window
    update -->|"State"| menu
    tick -->|"install, puis quitte"| script["install.ps1 de la nouvelle version"]
    script -->|"remplace et relance"| exe["notchvox.exe"]

    classDef new fill:#d4f8d4,stroke:#2e7d32
    class update,window,menu new
```

### Components

- **`update.rs`** garde un seul état pour toute l'application, comme `agent::found()`. Le réseau et le disque sont sur un autre fil.
- **`Island::tick`** lance la recherche, et relance Notchvox quand la mise à jour est prête et que rien n'est en cours.
- **`Control::update_button`** dessine le bouton : en bas de la barre latérale, ou dans la barre de titre quand la fenêtre est étroite (sa taille par défaut).

### Data model

`Config::updates: bool`, vrai par défaut. Faux si `config.toml` est illisible : ce fichier l'avait peut-être coupé.

### Lifecycle

```mermaid
stateDiagram-v2
    [*] --> Nothing
    Nothing --> Found : version plus récente
    Found --> Loading : clic
    Loading --> Ready : SHA-256 correct
    Loading --> Failed : coupure ou fichier différent
    Failed --> Loading : Réessayer
    Ready --> [*] : rien en cours, ou clic sur Relancer
```

### Main flow

```mermaid
sequenceDiagram
    actor User
    participant W as window.rs
    participant U as update.rs
    participant G as GitHub
    participant I as Island::tick
    participant S as install.ps1

    I->>U: look_sometimes (au démarrage, puis chaque jour)
    U->>G: GET releases/latest
    G-->>U: version, adresse, SHA-256
    U-->>W: Found
    User->>W: clic
    W->>U: start
    U->>G: télécharge l'archive
    U->>U: compare le SHA-256, extrait
    U-->>I: Ready
    I->>I: attend la fin d'une dictée ou d'une réponse
    I->>S: install, puis quitte
    S->>S: remplace le programme
    S-->>User: la nouvelle version s'ouvre et le dit
```

L'installateur est celui de la nouvelle version. Il ne touche qu'au dossier du programme : le raccourci va dans le dossier temporaire et la clé de démarrage n'est pas lue, donc un choix de l'utilisateur ne revient pas.

## Alternatives considered

| Option | Why rejected |
|--------|--------------|
| Télécharger d'avance, comme Grok Bot | Notchvox promet de ne rien faire sans qu'on le demande |
| Relancer `get.ps1` | Pas de pourcentage, pas de message d'erreur, et une fenêtre PowerShell visible |
| Une bibliothèque de mise à jour | Une dépendance de plus pour ce que Windows et l'installateur font déjà |

## Risks and mitigations

| Risk | Impact | Mitigation |
|------|--------|------------|
| Le SHA-256 vient de GitHub, comme le fichier : il protège d'un fichier abîmé, pas d'un compte GitHub volé | High | HTTPS, adresse du dépôt fixée dans le code ; la signature SignPath comblera ce manque |
| L'installation échoue après la fermeture | Medium | Le script relance ce qui est installé, et Notchvox dit que la mise à jour a échoué |
| Texte perdu au redémarrage | Medium | Une question à moitié écrite ou un prompt préparé fait attendre un clic sur « Relancer » |
| La 0.1.1 n'a pas ce code | Low | Une dernière installation avec la commande PowerShell |

## Test strategy

- **Unit:** comparaison des versions, lecture de la réponse de GitHub, SHA-256, adresse étrangère refusée.
- **Integration:** extraction et installation dans un dossier temporaire.
- **Manual:** une copie numérotée 0.1.0 se met à jour vers la vraie 0.1.1 publiée ; captures de chaque état.
