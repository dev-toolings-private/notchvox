# Times 20 spoken orders with your own provider, without carrying any out: the sounds are
# made by a voice of Windows, and the windows are a made-up folder and a made-up page.
# Orca must be open: it is read on this PC only.
#
#   powershell -ExecutionPolicy Bypass -File scripts\order-bench.ps1
#
# With -Act, carries out seven orders instead, in those two windows only. Leave the mouse
# and the keyboard alone meanwhile, about 20 seconds. With -Sounds, only makes the sounds.
# With -Local, nothing is sent: only the orders that this PC understands alone are timed.
param([switch]$Act, [switch]$Prepare, [switch]$Sounds, [switch]$Local, [switch]$Clean)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$made = Join-Path $root 'target\orders'
$folder = Join-Path $made 'Notchvox-essai'

function Remove-Windows {
    $shell = New-Object -ComObject Shell.Application
    foreach ($w in @($shell.Windows())) { try { if ($w.Document.Folder.Self.Path -like "$folder*") { $w.Quit() } } catch {} }
    # Only the Chrome of this profile.
    Get-CimInstance Win32_Process -Filter "Name='chrome.exe'" |
        Where-Object { $_.CommandLine -like "*$made\chrome*" } |
        ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
}

if ($Clean) {
    Remove-Windows
    Start-Sleep -Seconds 1
    if (Test-Path $made) { Remove-Item $made -Recurse -Force -Confirm:$false }
    return
}

Remove-Windows
New-Item -ItemType Directory -Force (Join-Path $folder 'Photos'), (Join-Path $folder 'Archives') | Out-Null
foreach ($name in 'Budget 2026', 'Facture mars', 'Notes de voyage', 'Recette') { '' | Out-File (Join-Path $folder "$name.txt") }
$page = Join-Path $made 'page.html'
@'
<!doctype html><html lang="fr"><meta charset="utf-8"><title>Notchvox-essai</title>
<body style="font:16px sans-serif"><nav><a href="#a">Accueil</a> <a href="#p">Paramètres</a> <a href="#l">Langue</a></nav>
<label>Titre <input id="t"></label> <label>Message <textarea></textarea></label>
<fieldset><legend>Priorité</legend><label><input type="radio" name="p">Basse</label><label><input type="radio" name="p">Haute</label></fieldset>
<button>Envoyer</button> <button>Annuler</button> <button>Page suivante</button>
<p>Mot de passe <input type="password" value="hunter2"></p>
<script>
let sent = ''
const tell = () => {
  const high = document.querySelectorAll('[type=radio]')[1].checked ? 'Haute' : ''
  document.title = `Notchvox-essai title=${document.querySelector('#t').value} message=${document.querySelector('textarea').value} ${high} ${sent}`
}
document.querySelector('button').onclick = () => { sent = 'sent' }
for (const event of ['input', 'click', 'change']) document.addEventListener(event, () => setTimeout(tell))
</script></body></html>
'@ | Out-File $page -Encoding utf8

# A page that is one single drawing: Windows describes nothing of it. What is clicked and
# typed goes to its title.
$view = Join-Path $made 'vue.html'
@'
<!doctype html><html lang="fr"><meta charset="utf-8"><title>Notchvox-vue</title>
<style>body{margin:0;background:#313338;overflow:hidden}</style><canvas id="c" width="1240" height="720"></canvas><script>
const g = c.getContext('2d'), places = {}; let clicked = '', typed = '', writes = false
const box = (name, x, y, w, h, colour) => { places[name] = [x, y, w, h]; if (colour) { g.fillStyle = colour; g.fillRect(x, y, w, h) } }
const text = (words, x, y, size = 15, colour = '#dbdee1', bold = '') => { g.fillStyle = colour; g.font = `${bold} ${size}px Segoe UI`; g.fillText(words, x, y) }
const icon = (name, x, y, draw) => { box(name, x, y, 32, 32); g.save(); g.translate(x + 16, y + 16); g.strokeStyle = g.fillStyle = '#b5bac1'; g.lineWidth = 2; draw(); g.restore() }
g.fillStyle = '#2b2d31'; g.fillRect(0, 0, 240, 720); text('Atelier du jeudi', 16, 32, 17, '#fff', 'bold')
;['général', 'annonces', 'vacances', 'photos', 'musique'].forEach((name, i) => { box(name, 8, 60 + i * 38, 224, 34, i == 0 ? '#404249' : null); text('#  ' + name, 20, 82 + i * 38) })
text('Kim', 16, 695, 14)
icon('micro', 100, 674, () => { g.beginPath(); g.roundRect(-4, -10, 8, 13, 4); g.fill(); g.beginPath(); g.arc(0, -1, 8, 0, Math.PI); g.moveTo(0, 7); g.lineTo(0, 11); g.stroke() })
icon('casque', 146, 674, () => { g.beginPath(); g.arc(0, 2, 9, Math.PI, 0); g.stroke(); g.fillRect(-11, 1, 5, 9); g.fillRect(6, 1, 5, 9) })
icon('reglages', 192, 674, () => { for (let i = 0; i < 8; i++) { g.rotate(Math.PI / 4); g.fillRect(-2, -11, 4, 6) } g.beginPath(); g.arc(0, 0, 6, 0, 7); g.stroke() })
const message = (who, colour, words, y) => { g.fillStyle = colour; g.beginPath(); g.arc(280, y, 18, 0, 7); g.fill(); text(who, 312, y - 4, 15, '#fff', 'bold'); text(words, 312, y + 18)
  icon('pouce ' + who.toLowerCase(), 1080, y - 16, () => { g.fillRect(-9, -1, 5, 10); g.beginPath(); g.moveTo(-3, -1); g.lineTo(1, -10); g.lineTo(4, -9); g.lineTo(3, -2); g.lineTo(9, -2); g.lineTo(8, 9); g.lineTo(-3, 9); g.closePath(); g.stroke() }) }
message('Camille', '#e67e22', 'La réunion est déplacée à jeudi 14 h, en salle Bleue.', 100)
message('Noa', '#3498db', 'Je ramène les affiches. Il manque encore le devis de l’imprimeur.', 190)
message('Sacha', '#9b59b6', 'Le devis est arrivé : 240 euros, à valider avant demain soir.', 280)
text('Salon vocal : 3 personnes', 300, 400); box('rejoindre', 520, 376, 120, 38, '#248046'); text('Rejoindre', 546, 400, 15, '#fff', 'bold')
box('gomme', 300, 460, 48, 48, '#404249'); g.save(); g.translate(324, 484); g.rotate(-.7); g.fillStyle = '#f5a3b7'; g.fillRect(-14, -7, 18, 14); g.fillStyle = '#fff'; g.fillRect(4, -7, 10, 14); g.restore()
box('pinceau', 356, 460, 48, 48, '#404249'); g.strokeStyle = '#c69c6d'; g.lineWidth = 5; g.beginPath(); g.moveTo(392, 472); g.lineTo(378, 488); g.stroke(); g.fillStyle = '#5865f2'; g.beginPath(); g.arc(374, 493, 6, 0, 7); g.fill()
;[['rouge', '#e74c3c'], ['vert', '#2ecc71'], ['bleu', '#3498db'], ['jaune', '#f1c40f']].forEach(([name, colour], i) => box(name, 430 + i * 50, 464, 40, 40, colour))
box('champ', 260, 620, 820, 48, '#383a40'); text('Écrire un message dans général', 280, 650, 15, '#949ba4'); box('envoyer', 1100, 620, 110, 48, '#5865f2'); text('Envoyer', 1126, 650, 15, '#fff', 'bold')
const tell = () => { document.title = `Notchvox-vue clicked=${clicked} typed=${typed}` }
c.onmousedown = event => { for (const [name, [x, y, w, h]] of Object.entries(places)) if (event.offsetX >= x && event.offsetX <= x + w && event.offsetY >= y && event.offsetY <= y + h) { clicked = name; writes = name == 'champ' } tell() }
document.onkeydown = event => { if (writes && event.key.length == 1) typed += event.key; tell() }
</script></html>
'@ | Out-File $view -Encoding utf8

Add-Type -AssemblyName System.Speech
$voice = New-Object System.Speech.Synthesis.SpeechSynthesizer
$french = $voice.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Culture.Name -like 'fr*' } | Select-Object -First 1
if (-not $french) { throw 'No French voice in Windows' }
$voice.SelectVoice($french.VoiceInfo.Name)
$format = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, 'Sixteen', 'Mono')
$orders = [regex]::Matches((Get-Content (Join-Path $root 'src\order.rs') -Raw -Encoding UTF8), '(?m)^\s+\("(explorer|chrome|Orca|vue)", "([^"]+)", "')
for ($i = 0; $i -lt $orders.Count; $i++) {
    $voice.SetOutputToWaveFile((Join-Path $made ('{0:d2}.wav' -f $i)), $format)
    $voice.Speak($orders[$i].Groups[2].Value)
}
$voice.Dispose()
if ($Sounds) { return }

Start-Process explorer.exe "`"$folder`""
$chrome = "$env:ProgramFiles\Google\Chrome\Application\chrome.exe"
$quiet = "--user-data-dir=`"$made\chrome`"", '--no-first-run', '--no-default-browser-check', '--force-renderer-accessibility'
$address = { param($file) "file:///$($file -replace '\\','/')" }
Start-Process $chrome ($quiet + '--window-size=1000,700' + '--new-window' + "`"$(& $address $page)`"")
# A Chrome that is still starting loses the second window.
Start-Sleep -Seconds 2
Start-Process $chrome ($quiet + '--window-size=1260,760' + "`"--app=$(& $address $view)`"")
"$($orders.Count) orders ready"
if ($Prepare) { return }
Start-Sleep -Seconds 3
$test = if ($Act) { 'acts_for_real' } else { 'orders_for_real' }
if ($Local) { $env:NOTCHVOX_LOCAL = '1' }
try { cargo test $test -- --ignored --nocapture } finally { $env:NOTCHVOX_LOCAL = $null; & $PSCommandPath -Clean }
