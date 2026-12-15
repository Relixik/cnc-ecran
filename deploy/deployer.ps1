# Compile pour le CB1 (via Docker) puis installe et redémarre l'écran CNC.
# Adresse, utilisateur et mot de passe : deploy\cible.psd1 (ignoré par git, modèle : cible.exemple.psd1) ou paramètres.
# Usage : powershell -File deploy\deployer.ps1 [-Ip ...] [-User ...] [-Password ...] [-SansCompiler] [-Force] [-Macros Demander|Garder|Remplacer]
param(
    [string]$Ip,
    [string]$User,
    [string]$Password,
    [string]$HostKey,
    [switch]$SansCompiler,
    # Redémarre même si l'état de l'écran est illisible (appli plantée).
    [switch]$Force,
    # Macros du CB1 différentes de deploy\macros.txt : les remplacer (copie gardée en macros.txt.bak) ou les garder.
    [ValidateSet("Demander", "Garder", "Remplacer")]
    [string]$Macros = "Demander"
)
$ErrorActionPreference = "Stop"
$racine = Split-Path -Parent $PSScriptRoot
$fichier = Join-Path $PSScriptRoot "cible.psd1"
$cible = if (Test-Path $fichier) { Import-PowerShellDataFile $fichier } else { @{} }
if (-not $Ip) { $Ip = $cible.Ip }
if (-not $User) { $User = $cible.User }
if (-not $Password) { $Password = $cible.Password }
if (-not $HostKey) { $HostKey = $cible.HostKey }
if (-not ($Ip -and $User -and $Password)) {
    throw "carte inconnue : copier deploy\cible.exemple.psd1 en deploy\cible.psd1 et le remplir"
}
$bin = Join-Path $racine "target-cb1\aarch64-unknown-linux-gnu\release\cnc-ecran"

if (-not $SansCompiler) {
    docker build -q -t cnc-ecran-cross (Join-Path $racine "deploy") | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "échec de l'image Docker" }
    docker run --rm -v "${racine}:/src" -v cnc-ecran-cargo:/usr/local/cargo/registry -w /src `
        -e CARGO_TARGET_DIR=/src/target-cb1 cnc-ecran-cross `
        cargo build --release --target aarch64-unknown-linux-gnu
    if ($LASTEXITCODE -ne 0) { throw "échec de la compilation" }
}

$ssh = @("-batch", "-pw", $Password)
# Sans empreinte, PuTTY prend celle acceptée à la première connexion manuelle (plink utilisateur@adresse).
if ($HostKey) { $ssh += @("-hostkey", $HostKey) }
pscp @ssh -q $bin "${User}@${Ip}:/home/${User}/cnc-ecran/cnc-ecran.new"
if ($LASTEXITCODE -ne 0) { throw "échec de la copie du programme" }
pscp @ssh -q (Join-Path $racine "deploy\cnc-ecran.service") "${User}@${Ip}:/tmp/cnc-ecran.service"
if ($LASTEXITCODE -ne 0) { throw "échec de la copie du service" }
# Les fins de ligne Windows (CRLF) cassent le script bash côté CB1 : on les retire.
$distant = @"
set -e
S() { echo '$Password' | sudo -S "`$@" 2>&1 | grep -v 'password for' || true; }
if [ -f /tmp/cnc-ecran-macros.txt ]; then
  mkdir -p ~/.config/cnc-ecran
  if [ -f ~/.config/cnc-ecran/macros.txt ]; then cp ~/.config/cnc-ecran/macros.txt ~/.config/cnc-ecran/macros.txt.bak; fi
  tr -d '\r' < /tmp/cnc-ecran-macros.txt > ~/.config/cnc-ecran/macros.txt && rm /tmp/cnc-ecran-macros.txt
  echo 'macros remplacées (ancienne version : ~/.config/cnc-ecran/macros.txt.bak)'
fi
mv ~/cnc-ecran/cnc-ecran.new ~/cnc-ecran/cnc-ecran && chmod +x ~/cnc-ecran/cnc-ecran
sed -i 's/__USER__/$User/g' /tmp/cnc-ecran.service
S install -m 644 /tmp/cnc-ecran.service /etc/systemd/system/cnc-ecran.service
# Guillemets en octal (\042) : PowerShell 5 retire les " des arguments passés à plink.
printf 'SUBSYSTEM==\042tty\042, KERNEL==\042tty[01]\042, GROUP=\042tty\042, MODE=\0420660\042\n' > /tmp/60-cnc-ecran-tty0.rules
S install -m 644 /tmp/60-cnc-ecran-tty0.rules /etc/udev/rules.d/60-cnc-ecran-tty0.rules
S udevadm control --reload
S udevadm trigger --subsystem-match=tty
# Bouton « Éteindre le CB1 » : cette seule commande, sans mot de passe, vérifiée par visudo avant installation.
printf '%s ALL=(root) NOPASSWD: /usr/bin/systemctl poweroff\n' $User > /tmp/cnc-ecran-poweroff
if echo '$Password' | sudo -S visudo -cf /tmp/cnc-ecran-poweroff >/dev/null 2>&1; then
  S install -m 440 -o root -g root /tmp/cnc-ecran-poweroff /etc/sudoers.d/cnc-ecran-poweroff
fi
S systemctl daemon-reload
# L'interface web de l'écran remplace CNCjs (qui bloquerait aussi le port série).
S systemctl disable --now cncjs.service
S systemctl enable cnc-ecran.service
# Second contrôle sur place : la session SSH a pris quelques secondes depuis celui du PC. Sans les guillemets (cf. \042).
# `closing_refused` est la règle de l'appli ; les autres champs couvrent un écran plus ancien.
if curl -s -m 5 http://localhost/api/state | grep -Eq '(closing_refused|job_running|moving|homing).:true|state_kind.:[25][,}]'; then
  echo 'machine en mouvement ou broche en marche : redémarrage annulé, le nouveau programme sera pris au prochain démarrage' >&2; exit 3
fi
S systemctl restart cnc-ecran.service
sleep 2; systemctl is-active cnc-ecran
"@ -replace "`r", ""
# Juste avant le redémarrage : il couperait la liaison, plus de STOP pour un usinage, un jog ou un $H en cours, ni pour
# la défonceuse sur le relais. L'appli refuse alors elle-même de fermer le port : `closing_refused`.
try { $etat = Invoke-RestMethod -TimeoutSec 5 "http://${Ip}/api/state" } catch { $etat = $null }
if (-not $etat -and -not $Force) {
    throw "état de l'écran illisible sur http://${Ip} : déploiement annulé (relancer avec -Force si l'appli est arrêtée)"
}
# Les autres champs couvrent un écran d'avant `closing_refused` (`homing` et `state_kind` : d'avant `moving`).
if ($etat -and ($etat.closing_refused -or $etat.job_running -or $etat.moving -or $etat.homing -or $etat.state_kind -in 2, 5)) {
    throw "machine en mouvement ou broche en marche sur le CB1 : déploiement annulé, relancer avec -SansCompiler une fois tout arrêté"
}
# Les macros ne passent pas par le contrôle de course : celles du CB1 qui diffèrent des macros par défaut sont montrées,
# et celles qui vont en cotes machine X/Y (G53, G28, G30), donc sur ou au-delà des contacts d'origine, signalées.
$defaut = Join-Path $racine "deploy\macros.txt"
$lignes = { param($t) @($t -split "`r?`n" | ForEach-Object { $_.Trim() } | Where-Object { $_ -and -not $_.StartsWith("#") }) }
$surCb1 = (plink @ssh -ssh "${User}@${Ip}" "cat ~/.config/cnc-ecran/macros.txt 2>/dev/null || true") -join "`n"
if ($LASTEXITCODE -ne 0) { throw "lecture des macros du CB1 impossible" }
$a = & $lignes $surCb1
$b = & $lignes ([IO.File]::ReadAllText($defaut))
if ($a.Count -gt 0 -and (Compare-Object $a $b -SyncWindow 0)) {
    Write-Host "Macros du CB1, différentes des macros par défaut :"
    foreach ($l in $a) {
        $cmds = ($l -split "\|", 2)[-1]
        $risque = $cmds -match "(?i)G0*(28|30)(?![.\d])" -or ($cmds -split ";" | Where-Object { $_ -match "(?i)G0*53(?![.\d])" -and $_ -match "(?i)[XY]\s*-?[\d.]" })
        if ($risque) { Write-Host "  ! $l" -ForegroundColor Yellow; Write-Host "      va en cotes machine X/Y : contacts d'origine, ou au-delà" -ForegroundColor Yellow }
        else { Write-Host "    $l" }
    }
    Write-Host "Macros par défaut :"
    foreach ($l in $b) { Write-Host "    $l" }
    $choix = $Macros
    if ($choix -eq "Demander") {
        $r = Read-Host "Remplacer les macros du CB1 par celles par défaut ? (o/N)"
        $choix = if ($r -match "^[oOyY]") { "Remplacer" } else { "Garder" }
    }
    if ($choix -eq "Remplacer") {
        pscp @ssh -q $defaut "${User}@${Ip}:/tmp/cnc-ecran-macros.txt"
        if ($LASTEXITCODE -ne 0) { throw "échec de la copie des macros" }
    } else { Write-Host "Macros du CB1 gardées." }
}
plink @ssh -ssh "${User}@${Ip}" $distant
if ($LASTEXITCODE -ne 0) { throw "échec de l'installation sur le CB1 (code $LASTEXITCODE)" }
