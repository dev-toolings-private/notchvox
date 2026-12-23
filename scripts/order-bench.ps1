# Times 20 spoken orders with your own provider, without carrying any out: the sounds are
# made by a voice of Windows, and the windows are a made-up folder and a made-up page.
# Orca must be open: it is read on this PC only.
#
#   powershell -ExecutionPolicy Bypass -File scripts\order-bench.ps1
#
# With -Act, carries out seven orders instead, in those two windows only. Leave the mouse
# and the keyboard alone meanwhile, about 20 seconds. With -Sounds, only makes the sounds.
param([switch]$Act, [switch]$Prepare, [switch]$Sounds, [switch]$Clean)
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

Add-Type -AssemblyName System.Speech
$voice = New-Object System.Speech.Synthesis.SpeechSynthesizer
$french = $voice.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Culture.Name -like 'fr*' } | Select-Object -First 1
if (-not $french) { throw 'No French voice in Windows' }
$voice.SelectVoice($french.VoiceInfo.Name)
$format = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, 'Sixteen', 'Mono')
$orders = [regex]::Matches((Get-Content (Join-Path $root 'src\order.rs') -Raw -Encoding UTF8), '(?m)^\s+\("(explorer|chrome|Orca)", "([^"]+)", "')
for ($i = 0; $i -lt $orders.Count; $i++) {
    $voice.SetOutputToWaveFile((Join-Path $made ('{0:d2}.wav' -f $i)), $format)
    $voice.Speak($orders[$i].Groups[2].Value)
}
$voice.Dispose()
if ($Sounds) { return }

Start-Process explorer.exe "`"$folder`""
$chrome = "$env:ProgramFiles\Google\Chrome\Application\chrome.exe"
Start-Process $chrome "--user-data-dir=`"$made\chrome`"", '--no-first-run', '--no-default-browser-check', '--force-renderer-accessibility', '--window-size=1000,700', '--new-window', "`"file:///$($page -replace '\\','/')`""
"$($orders.Count) orders ready"
if ($Prepare) { return }
Start-Sleep -Seconds 3
$test = if ($Act) { 'acts_for_real' } else { 'orders_for_real' }
try { cargo test $test -- --ignored --nocapture } finally { & $PSCommandPath -Clean }
