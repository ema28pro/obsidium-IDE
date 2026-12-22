# Instala en silencio, abre Obsidium como lo haria el acceso directo y comprueba que sirve la interfaz
# y arranca el motor de extensiones con los archivos instalados. Lo hace dos veces: por defecto (Bun) y con Node
# sin Copilot ni Mermaid, desinstalando en silencio entre medias para comprobar que no queda nada.
$ErrorActionPreference = 'Stop'
$setup = Get-ChildItem target/release/bundle/nsis/*-setup.exe | Select-Object -First 1
if (-not $setup) { throw 'No se encontro el instalador en target/release/bundle/nsis' }
$dir = "$env:LOCALAPPDATA\Obsidium"
$hidden = 'out-workbench', 'out-exthost', 'vscode'
New-Item -ItemType Directory -Force entrega | Out-Null

function Test-Instalacion {
    param(
        [string[]]$InstallerArgs,
        [string]$Motor,
        [string[]]$Presentes,
        [string[]]$Ausentes,
        [hashtable]$Registro,
        [string]$Captura
    )

    $run = Start-Process $setup.FullName -ArgumentList $InstallerArgs -Wait -PassThru
    if ($run.ExitCode) { throw "El instalador ($($InstallerArgs -join ' ')) termino con codigo $($run.ExitCode)" }

    foreach ($file in $Presentes) {
        if (-not (Test-Path "$dir\$file")) {
            $motivo = Get-Content "$env:TEMP\obsidium-node.log" -Raw -ErrorAction SilentlyContinue
            $opciones = Get-ItemProperty 'HKCU:\Software\Obsidium\Instalador' -ErrorAction SilentlyContinue | Select-Object Motor, Copilot, Mermaid
            throw "Falta $file en $dir. Opciones: $opciones. Descarga de Node: $motivo"
        }
    }
    foreach ($file in $Ausentes) {
        if (Test-Path "$dir\$file") { throw "No deberia estar $file en $dir" }
    }
    if (-not (Test-Path 'HKCU:\Software\Classes\Directory\shell\Obsidium\command')) { throw 'Falta "Abrir con Obsidium"' }
    if (-not (Test-Path "$env:LOCALAPPDATA\Microsoft\WindowsApps\obsidium.cmd")) { throw 'Falta el comando obsidium' }

    $reg = Get-ItemProperty 'HKCU:\Software\Obsidium\Instalador'
    foreach ($k in $Registro.Keys) {
        if ($reg.$k -ne $Registro[$k]) { throw "Registro Instalador.$k = '$($reg.$k)', esperado '$($Registro[$k])'" }
    }

    # Si algo siguiera leyendo el arbol de compilacion, aqui no lo encontraria.
    $hidden | ForEach-Object { if (Test-Path $_) { Rename-Item $_ "$_.oculto" } }
    # Con un proceso elevado, como en GitHub, WebView2 no atiende la variable de entorno; la directiva de la maquina, si.
    $policy = 'HKLM:\Software\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments'
    New-Item -Force $policy | Out-Null
    Set-ItemProperty $policy 'obsidium.exe' '--remote-debugging-port=9333'
    $app = $null
    try {
        $app = Start-Process "$dir\obsidium.exe" -PassThru
        $proc = $null
        for ($i = 0; $i -lt 90 -and -not $proc; $i++) {
            Start-Sleep 1
            if ($app.HasExited) { throw "Obsidium se cerro con codigo $($app.ExitCode)" }
            $proc = Get-CimInstance Win32_Process -Filter "Name='$Motor'" | Where-Object { $_.ExecutablePath -eq "$dir\$Motor" }
        }
        if (-not $proc) { throw "El motor de extensiones ($Motor) no arranco en 90 s" }
        & "$dir\$Motor" src-tauri/installer/comprobar.mjs 9333 $Captura
        if ($LASTEXITCODE) { throw 'La interfaz no termino de cargar' }
        if (-not (Get-Process -Id $proc[0].ProcessId -ErrorAction SilentlyContinue)) { throw "El motor de extensiones ($Motor) se cerro solo" }
        "Obsidium instalado ($Motor) abre y arranca su motor de extensiones ($i s)"
    } catch {
        # Lo que se ve en pantalla y los procesos, para saber que paso.
        $lines = Get-CimInstance Win32_Process -Filter "Name='obsidium.exe' or Name='bun.exe' or Name='node.exe' or Name='msedgewebview2.exe'" |
            ForEach-Object { "$($_.Name) $($_.ProcessId) $($_.CommandLine)" }
        $lines | Set-Content entrega/diagnostico.txt
        $browser = $lines | Where-Object { $_ -like 'msedgewebview2*' -and $_ -notlike '*--type=*' } | Select-Object -First 1
        "::error title=Diagnostico::procesos=$(@($lines).Count) puerto=$($browser -like '*remote-debugging-port*') ventana='$((Get-Process -Id $app.Id -ErrorAction SilentlyContinue).MainWindowTitle)'"
        try {
            Add-Type -AssemblyName System.Windows.Forms, System.Drawing
            $area = [Windows.Forms.SystemInformation]::VirtualScreen
            $image = [Drawing.Bitmap]::new($area.Width, $area.Height)
            [Drawing.Graphics]::FromImage($image).CopyFromScreen($area.Location, [Drawing.Point]::Empty, $area.Size)
            $image.Save("$PWD\entrega\pantalla.png")
        } catch { "Sin captura de pantalla: $_" }
        throw
    } finally {
        Remove-Item $policy -Recurse -ErrorAction SilentlyContinue
        if ($app -and -not $app.HasExited) { Stop-Process -Id $app.Id -Force }
        Get-CimInstance Win32_Process -Filter "Name='bun.exe' or Name='node.exe'" |
            Where-Object { $_.ExecutablePath -like "$dir\*" } |
            ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
        Start-Sleep 2
        $hidden | ForEach-Object { if (Test-Path "$_.oculto") { Rename-Item "$_.oculto" $_ } }
    }
}

function Desinstalar-Y-Comprobar {
    $un = Start-Process "$dir\uninstall.exe" -ArgumentList '/S' -Wait -PassThru
    if ($un.ExitCode) { throw "El desinstalador termino con codigo $($un.ExitCode)" }
    # NSIS copia uninstall.exe a TEMP para poder borrarse y terminar la limpieza despues de salir el primer proceso.
    $restos = @(
        $dir,
        "$env:LOCALAPPDATA\Microsoft\WindowsApps\obsidium.cmd",
        'HKCU:\Software\Obsidium\Instalador',
        'HKCU:\Software\Classes\Directory\shell\Obsidium',
        'HKCU:\Software\Classes\Directory\Background\shell\Obsidium'
    )
    for ($i = 0; $i -lt 120 -and ($restos | Where-Object { Test-Path $_ }); $i++) {
        Start-Sleep -Milliseconds 250
    }
    $quedan = $restos | Where-Object { Test-Path $_ }
    if ($quedan) {
        $archivos = Get-ChildItem $dir -Recurse -Force -ErrorAction SilentlyContinue | Select-Object -First 15 | ForEach-Object { $_.FullName.Substring($dir.Length) }
        throw "Quedaron restos tras desinstalar: $($quedan -join ', '). Dentro: $($archivos -join ', ')"
    }
    'Desinstalacion en silencio limpia'
}

# Cada paso se prueba aunque falle el anterior; los fallos salen como avisos de GitHub.
$script:fallos = 0
function Probar([string]$Nombre, [scriptblock]$Paso) {
    try { & $Paso } catch {
        $script:fallos++
        "::error title=$Nombre::$("$_" -replace '\r?\n', ' ')"
    }
}

Probar 'Instalacion normal' { Test-Instalacion `
    -InstallerArgs @('/S') `
    -Motor 'bun.exe' `
    -Presentes @('obsidium.exe', 'bun.exe', 'out-workbench\product.json', 'out-workbench\extensions\copilot', 'out-workbench\extensions\mermaid-markdown-features', 'out-exthost\bootstrap-exthost.js', 'out-exthost\node_modules', 'licencias') `
    -Ausentes @('node.exe') `
    -Registro @{ Motor = 'bun'; Copilot = '1'; Mermaid = '1' } `
    -Captura 'entrega/captura.png' }

Probar 'Desinstalacion' { Desinstalar-Y-Comprobar }

Probar 'Instalacion con Node' { Test-Instalacion `
    -InstallerArgs @('/S', '/MOTOR=node', '/COPILOT=0', '/MERMAID=0') `
    -Motor 'node.exe' `
    -Presentes @('obsidium.exe', 'node.exe', 'out-workbench\product.json', 'out-exthost\bootstrap-exthost.js', 'out-exthost\node_modules', 'licencias') `
    -Ausentes @('bun.exe', 'out-workbench\extensions\copilot', 'out-workbench\extensions\mermaid-markdown-features') `
    -Registro @{ Motor = 'node'; Copilot = '0'; Mermaid = '0' } `
    -Captura 'entrega/captura-node.png' }

if ($script:fallos) { exit 1 }
