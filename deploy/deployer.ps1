# Compile pour le CB1 (via Docker) puis installe et redémarre l'écran CNC.
# Usage : powershell -File deploy\deployer.ps1 [-Ip 192.168.1.50] [-SansCompiler]
param(
    [string]$Ip = "192.168.1.50",
    [string]$User = "cnc",
    [string]$Password = "",
    [string]$HostKey = "",
    [switch]$SansCompiler
)
$ErrorActionPreference = "Stop"
$racine = Split-Path -Parent $PSScriptRoot
$bin = Join-Path $racine "target-cb1\aarch64-unknown-linux-gnu\release\cnc-ecran"

if (-not $SansCompiler) {
    docker build -q -t cnc-ecran-cross (Join-Path $racine "deploy") | Out-Null
    docker run --rm -v "${racine}:/src" -v cnc-ecran-cargo:/usr/local/cargo/registry -w /src `
        -e CARGO_TARGET_DIR=/src/target-cb1 cnc-ecran-cross `
        cargo build --release --target aarch64-unknown-linux-gnu
    if ($LASTEXITCODE -ne 0) { throw "échec de la compilation" }
}

# Redémarrer en plein usinage couperait la liaison : la défonceuse, sans relais, continuerait de tourner.
try { $etat = Invoke-RestMethod -TimeoutSec 5 "http://${Ip}/api/state" } catch { $etat = $null }
if ($etat -and $etat.job_running) { throw "usinage en cours sur le CB1 : déploiement annulé" }

$ssh = @("-batch", "-hostkey", $HostKey, "-pw", $Password)
pscp @ssh -q $bin "${User}@${Ip}:/home/${User}/cnc-ecran/cnc-ecran.new"
if ($LASTEXITCODE -ne 0) { throw "échec de la copie du programme" }
pscp @ssh -q (Join-Path $racine "deploy\cnc-ecran.service") "${User}@${Ip}:/tmp/cnc-ecran.service"
if ($LASTEXITCODE -ne 0) { throw "échec de la copie du service" }
# Les fins de ligne Windows (CRLF) cassent le script bash côté CB1 : on les retire.
$distant = @"
set -e
S() { echo $Password | sudo -S "`$@" 2>&1 | grep -v 'password for' || true; }
mv ~/cnc-ecran/cnc-ecran.new ~/cnc-ecran/cnc-ecran && chmod +x ~/cnc-ecran/cnc-ecran
S install -m 644 /tmp/cnc-ecran.service /etc/systemd/system/cnc-ecran.service
# Guillemets en octal (\042) : PowerShell 5 retire les " des arguments passés à plink.
printf 'SUBSYSTEM==\042tty\042, KERNEL==\042tty[01]\042, GROUP=\042tty\042, MODE=\0420660\042\n' > /tmp/60-cnc-ecran-tty0.rules
S install -m 644 /tmp/60-cnc-ecran-tty0.rules /etc/udev/rules.d/60-cnc-ecran-tty0.rules
S udevadm control --reload
S udevadm trigger --subsystem-match=tty
# Bouton « Éteindre le CB1 » : cette seule commande, sans mot de passe, vérifiée par visudo avant installation.
printf '%s ALL=(root) NOPASSWD: /usr/bin/systemctl poweroff\n' $User > /tmp/cnc-ecran-poweroff
if echo $Password | sudo -S visudo -cf /tmp/cnc-ecran-poweroff >/dev/null 2>&1; then
  S install -m 440 -o root -g root /tmp/cnc-ecran-poweroff /etc/sudoers.d/cnc-ecran-poweroff
fi
S systemctl daemon-reload
# L'interface web de l'écran remplace CNCjs (qui bloquerait aussi le port série).
S systemctl disable --now cncjs.service
S systemctl enable cnc-ecran.service
S systemctl restart cnc-ecran.service
sleep 2; systemctl is-active cnc-ecran
"@ -replace "`r", ""
plink @ssh -ssh "${User}@${Ip}" $distant
