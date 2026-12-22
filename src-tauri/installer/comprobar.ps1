# Instala en silencio, abre Obsidium como lo haria el acceso directo y comprueba que sirve la interfaz
# y arranca el motor de extensiones con los archivos instalados. Pensado para una maquina de compilacion limpia.
$ErrorActionPreference = 'Stop'
$setup = Get-ChildItem target/release/bundle/nsis/*-setup.exe | Select-Object -First 1
$run = Start-Process $setup.FullName -ArgumentList '/S' -Wait -PassThru
if ($run.ExitCode) { throw "El instalador termino con codigo $($run.ExitCode)" }
$dir = "$env:LOCALAPPDATA\Obsidium"
foreach ($file in 'obsidium.exe', 'bun.exe', 'out-workbench\product.json', 'out-exthost\bootstrap-exthost.js', 'out-exthost\node_modules', 'licencias') {
    if (-not (Test-Path "$dir\$file")) { throw "Falta $file en $dir" }
}
if (-not (Test-Path 'HKCU:\Software\Classes\Directory\shell\Obsidium\command')) { throw 'Falta "Abrir con Obsidium"' }
if (-not (Test-Path "$env:LOCALAPPDATA\Microsoft\WindowsApps\obsidium.cmd")) { throw 'Falta el comando obsidium' }
# Si algo siguiera leyendo el arbol de compilacion, aqui no lo encontraria.
$hidden = 'out-workbench', 'out-exthost', 'vscode'
$hidden | ForEach-Object { Rename-Item $_ "$_.oculto" }
New-Item -ItemType Directory -Force entrega | Out-Null
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9333'
try {
    $app = Start-Process "$dir\obsidium.exe" -PassThru
    $bun = $null
    for ($i = 0; $i -lt 90 -and -not $bun; $i++) {
        Start-Sleep 1
        if ($app.HasExited) { throw "Obsidium se cerro con codigo $($app.ExitCode)" }
        $bun = Get-CimInstance Win32_Process -Filter "Name='bun.exe'" | Where-Object { $_.ExecutablePath -eq "$dir\bun.exe" }
    }
    if (-not $bun) { throw 'El motor de extensiones no arranco en 90 s' }
    & "$dir\bun.exe" src-tauri/installer/comprobar.mjs 9333 entrega/captura.png
    if ($LASTEXITCODE) { throw 'La interfaz no termino de cargar' }
    if (-not (Get-Process -Id $bun[0].ProcessId -ErrorAction SilentlyContinue)) { throw 'El motor de extensiones se cerro solo' }
    "Obsidium instalado abre y arranca su motor de extensiones ($i s)"
} finally {
    if ($app -and -not $app.HasExited) { Stop-Process -Id $app.Id -Force }
    Start-Sleep 2
    $hidden | ForEach-Object { if (Test-Path "$_.oculto") { Rename-Item "$_.oculto" $_ } }
}
