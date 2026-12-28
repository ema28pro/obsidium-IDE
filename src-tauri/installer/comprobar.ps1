# Instala en silencio, abre Obsidium como lo haria el acceso directo y comprueba que sirve la interfaz y arranca el motor
# de extensiones con los archivos instalados. Lo repite con cada instalador y cada motor: el que ya hay en el equipo, el
# que se instala y el incluido. Entre medias desinstala y comprueba que no queda nada de Obsidium y que el motor sigue.
# Solo para GitHub Actions: quita el Node de la maquina.
# -Solo limita las pruebas a las que lleven ese texto en el nombre.
param([string]$Solo)
$ErrorActionPreference = 'Stop'
if (-not $env:GITHUB_ACTIONS) { throw 'Solo para GitHub Actions: instala y desinstala Node, Bun y Obsidium' }
$normal = (Get-Item entrega/*-instalador.exe).FullName
$sinInternet = (Get-Item entrega/*-instalador-sin-internet.exe).FullName
$dir = "$env:LOCALAPPDATA\Obsidium"
$fondos = 'out-workbench\out\vs\sessions\services\chatBackground\browser\media\koi-dark.webp'
$hidden = 'out-workbench', 'out-exthost', 'out-node', 'out-fondos', 'vscode'

# Ejecuta un programa con un tiempo limite; si se agota, dice que quedo abierto y lo cierra. No espera, como haria
# `Start-Process -Wait`, a lo que ese programa deje en marcha.
function Invoke-Programa([string]$Exe, [string[]]$Argumentos, [int]$Segundos = 240) {
    $opciones = if ($Argumentos) { @{ ArgumentList = $Argumentos } } else { @{} }
    $run = Start-Process $Exe -PassThru -NoNewWindow @opciones
    $null = $run.Handle
    if ($run.WaitForExit($Segundos * 1000)) { return $run.ExitCode }
    $todos = Get-CimInstance Win32_Process
    $hijos = @($todos | Where-Object ProcessId -eq $run.Id)
    for ($i = 0; $i -lt $hijos.Count; $i++) { $hijos += @($todos | Where-Object ParentProcessId -eq $hijos[$i].ProcessId) }
    Save-Pantalla
    $hijos | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    throw "$(Split-Path $Exe -Leaf) no termino en $Segundos s. Abiertos: $(($hijos | ForEach-Object { "$($_.Name) $($_.CommandLine)" }) -join ' || ')"
}

function Save-Pantalla {
    try {
        Add-Type -AssemblyName System.Windows.Forms, System.Drawing
        $area = [Windows.Forms.SystemInformation]::VirtualScreen
        $image = [Drawing.Bitmap]::new($area.Width, $area.Height)
        [Drawing.Graphics]::FromImage($image).CopyFromScreen($area.Location, [Drawing.Point]::Empty, $area.Size)
        $image.Save("$PWD\entrega\pantalla.png")
    } catch { Write-Host "Sin captura de pantalla: $_" }
}

function Test-Instalacion {
    param(
        [string]$Instalador = $normal,
        [string[]]$InstallerArgs,
        [string]$MotorRuta,
        [string[]]$Presentes,
        [string[]]$Ausentes,
        [hashtable]$Registro,
        [string]$Captura,
        [switch]$VerificarImportar
    )
    Remove-Item "$env:TEMP\obsidium-instalador.log" -ErrorAction SilentlyContinue
    $codigo = Invoke-Programa $Instalador $InstallerArgs
    if ($codigo) { throw "El instalador ($($InstallerArgs -join ' ')) termino con codigo $codigo" }

    foreach ($file in $Presentes) {
        if (-not (Test-Path "$dir\$file")) {
            $opciones = Get-ItemProperty 'HKCU:\Software\Obsidium\Instalador' -ErrorAction SilentlyContinue | Select-Object Motor, Copilot, Mermaid, Fondos
            throw "Falta $file en $dir. Opciones: $opciones"
        }
    }
    foreach ($file in $Ausentes) {
        if (Test-Path "$dir\$file") { throw "No deberia estar $file en $dir" }
    }
    foreach ($clase in 'Directory', '*') {
        if (-not (Test-Path -LiteralPath "HKCU:\Software\Classes\$clase\shell\Obsidium\command")) { throw "Falta `"Abrir con Obsidium`" en $clase" }
    }
    if (-not (Test-Path "$env:LOCALAPPDATA\Microsoft\WindowsApps\obsidium.cmd")) { throw 'Falta el comando obsidium' }
    $incluido = $MotorRuta -eq "$dir\node.exe"
    if ($incluido -eq (Test-Path "$dir\motor.txt")) { throw "motor.txt solo debe estar si el motor no es el incluido ($MotorRuta)" }
    if (-not $incluido) {
        $ruta = [IO.File]::ReadAllText("$dir\motor.txt").Trim()
        if ($ruta -ne $MotorRuta) { throw "motor.txt = '$ruta', esperado '$MotorRuta'" }
    }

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
            # Obsidium lanza antes ese mismo motor un instante para mirar su version: ese proceso no es el motor.
            $proc = Get-CimInstance Win32_Process -Filter "Name='$(Split-Path $MotorRuta -Leaf)'" | Where-Object { $_.ExecutablePath -eq $MotorRuta -and $_.CommandLine -like '*--type=extensionHost*' }
        }
        if (-not $proc) { throw "El motor de extensiones ($MotorRuta) no arranco en 90 s" }
        $mjsArgs = @('src-tauri/installer/comprobar.mjs', '9333', $Captura)
        if ($VerificarImportar) { $mjsArgs += '3' }
        if (Invoke-Programa $MotorRuta $mjsArgs) { throw 'La interfaz no termino de cargar' }
        if (-not (Get-Process -Id $proc[0].ProcessId -ErrorAction SilentlyContinue)) { throw "El motor de extensiones ($MotorRuta) se cerro solo" }
        if ($VerificarImportar) {
            $extRoot = "$env:APPDATA\com.fixerr.obsidium\workbench\extensions"
            $importOk = $false
            for ($j = 0; $j -lt 60 -and -not $importOk; $j++) {
                $faltan = @('mechatroner.rainbow-csv', 'editorconfig.editorconfig', 'mikestead.dotenv' | Where-Object { -not (Test-Path "$extRoot\$_-*") })
                $pend = (Get-ItemProperty 'HKCU:\Software\Obsidium\Instalador' -ErrorAction SilentlyContinue).PSObject.Properties['Importar']
                if (-not $faltan -and -not $pend) { $importOk = $true; break }
                Start-Sleep 1
            }
            if (-not $importOk) {
                $pend = (Get-ItemProperty 'HKCU:\Software\Obsidium\Instalador' -ErrorAction SilentlyContinue).PSObject.Properties['Importar']
                throw "La importacion desde VSCodium no termino en 60 s (faltan=$($faltan -join ', '), pendiente=$($null -ne $pend))"
            }
            "Importacion desde VSCodium comprobada ($j s)"
        }
        "Obsidium instalado ($MotorRuta) abre y arranca su motor de extensiones ($i s)"
    } catch {
        # Lo que se ve en pantalla y los procesos, para saber que paso.
        $lines = Get-CimInstance Win32_Process -Filter "Name='obsidium.exe' or Name='bun.exe' or Name='node.exe' or Name='msedgewebview2.exe'" |
            ForEach-Object { "$($_.Name) $($_.ProcessId) $($_.CommandLine)" }
        $lines | Set-Content entrega/diagnostico.txt
        $browser = $lines | Where-Object { $_ -like 'msedgewebview2*' -and $_ -notlike '*--type=*' } | Select-Object -First 1
        "::error title=Diagnostico::procesos=$(@($lines).Count) puerto=$($browser -like '*remote-debugging-port*') ventana='$((Get-Process -Id $app.Id -ErrorAction SilentlyContinue).MainWindowTitle)'"
        Save-Pantalla
        throw
    } finally {
        Remove-Item $policy -Recurse -ErrorAction SilentlyContinue
        if ($app -and -not $app.HasExited) { Stop-Process -Id $app.Id -Force }
        Get-CimInstance Win32_Process -Filter "Name='bun.exe' or Name='node.exe'" |
            Where-Object { $_.ExecutablePath -like "$dir\*" -or $_.CommandLine -like "*$dir\out-exthost\*" } |
            ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
        Start-Sleep 2
        $hidden | ForEach-Object { if (Test-Path "$_.oculto") { Rename-Item "$_.oculto" $_ } }
    }
}

function Desinstalar-Y-Comprobar {
    $codigo = Invoke-Programa "$dir\uninstall.exe" '/S'
    if ($codigo) { throw "El desinstalador termino con codigo $codigo" }
    # NSIS copia uninstall.exe a TEMP para poder borrarse y terminar la limpieza despues de salir el primer proceso.
    $restos = @(
        $dir,
        "$env:LOCALAPPDATA\Microsoft\WindowsApps\obsidium.cmd",
        'HKCU:\Software\Obsidium\Instalador',
        'HKCU:\Software\Classes\Directory\shell\Obsidium',
        'HKCU:\Software\Classes\Directory\Background\shell\Obsidium',
        'HKCU:\Software\Classes\*\shell\Obsidium'
    )
    for ($i = 0; $i -lt 120 -and ($restos | Where-Object { Test-Path -LiteralPath $_ }); $i++) {
        Start-Sleep -Milliseconds 250
    }
    $quedan = $restos | Where-Object { Test-Path -LiteralPath $_ }
    if ($quedan) {
        $archivos = Get-ChildItem $dir -Recurse -Force -ErrorAction SilentlyContinue | Select-Object -First 15 | ForEach-Object { $_.FullName.Substring($dir.Length) }
        throw "Quedaron restos tras desinstalar: $($quedan -join ', '). Dentro: $($archivos -join ', ')"
    }
    'Desinstalacion en silencio limpia'
}

function Con-Importacion {
    param([scriptblock]$Paso, [object[]]$Argumentos = @())
    $creados = [System.Collections.Generic.List[string]]::new()
    $dirsCreados = [System.Collections.Generic.List[string]]::new()
    function New-FakeFile([string]$Path, [string]$Content) {
        if (Test-Path $Path) { return }
        $pend = [System.Collections.Generic.Stack[string]]::new()
        $cur = Split-Path $Path -Parent
        while ($cur -and -not (Test-Path $cur)) {
            $pend.Push($cur)
            $cur = Split-Path $cur -Parent
        }
        while ($pend.Count -gt 0) {
            $d = $pend.Pop()
            New-Item -ItemType Directory -Path $d | Out-Null
            $dirsCreados.Add($d)
        }
        [IO.File]::WriteAllText($Path, $Content)
        $creados.Add($Path)
    }
    try {
        New-FakeFile "$env:APPDATA\VSCodium\User\settings.json" '{"editor.tabSize": 3}'
        New-FakeFile "$env:USERPROFILE\.vscode-oss\extensions\extensions.json" '[{"identifier":{"id":"mechatroner.rainbow-csv"}},{"identifier":{"id":"EditorConfig.EditorConfig"}},{"identifier":{"id":"mikestead.dotenv"}}]'
        & $Paso @Argumentos
    } finally {
        foreach ($f in $creados) { Remove-Item $f -Force -ErrorAction SilentlyContinue }
        for ($k = $dirsCreados.Count - 1; $k -ge 0; $k--) {
            $d = $dirsCreados[$k]
            if ((Test-Path $d) -and -not (Get-ChildItem $d -Force | Select-Object -First 1)) {
                Remove-Item $d -Force -ErrorAction SilentlyContinue
            }
        }
    }
}

# Cada paso se prueba aunque falle el anterior; los fallos salen como avisos de GitHub.
$script:fallos = 0
function Probar([string]$Nombre, [scriptblock]$Paso, [switch]$Siempre) {
    if (-not $Siempre -and $Nombre -notlike "*$Solo*") { return }
    "$(Get-Date -Format HH:mm:ss) $Nombre"
    try { & $Paso } catch {
        $script:fallos++
        $motivo = Get-Content "$env:TEMP\obsidium-instalador.log" -Raw -ErrorAction SilentlyContinue
        "::error title=$Nombre::$("$_. $motivo" -replace '\s+', ' ')"
        # Lo que quedo instalado haria fallar tambien a la prueba siguiente.
        if (Test-Path "$dir\uninstall.exe") { try { Desinstalar-Y-Comprobar } catch { "Tampoco se pudo desinstalar: $_" } }
    }
}

$base = 'obsidium.exe', 'out-workbench\product.json', 'out-exthost\bootstrap-exthost.js', 'out-exthost\node_modules', 'licencias'
$opcionales = 'out-workbench\extensions\copilot', 'out-workbench\extensions\mermaid-markdown-features'

Probar 'Con el Node del equipo' {
    $node = (Get-Command node -CommandType Application | Select-Object -First 1).Source
    Con-Importacion -Argumentos @($node) -Paso {
        param($node)
        Test-Instalacion `
            -InstallerArgs @('/S', '/COPILOT=0', '/MERMAID=0', '/FONDOS=1', '/IMPORTAR=VSCodium') `
            -MotorRuta $node `
            -Presentes $base `
            -Ausentes (@('node.exe', 'bun.exe', $fondos) + $opcionales) `
            -Registro @{ Motor = 'node'; Copilot = '0'; Mermaid = '0'; Importar = 'VSCodium|1|1' } `
            -Captura 'entrega/captura-node-equipo.png' `
            -VerificarImportar
    }
    if (-not (Test-Path $node)) { throw 'El Node del equipo ha desaparecido' }
}
Probar 'Desinstalar tras el Node del equipo' { Desinstalar-Y-Comprobar }

# Desde aqui la maquina no tiene ni Node ni Bun donde se buscan.
$aparte = "$env:SystemDrive\Mi Node"
Probar 'Quitar los motores' -Siempre {
    # Queda una copia fuera del PATH, para la prueba en la que se indica la ruta.
    New-Item -ItemType Directory -Force $aparte | Out-Null
    Copy-Item (Get-Command node -CommandType Application | Select-Object -First 1).Source $aparte
    $claves = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'
    Get-ItemProperty $claves | Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq 'Node.js' } | ForEach-Object {
        $null = Invoke-Programa msiexec.exe '/x', $_.PSChildName, '/qn', '/norestart'
    }
    $env:PATH = (@($env:PATH -split ';') | Where-Object { $_ -and -not (Test-Path "$_\node.exe") -and -not (Test-Path "$_\bun.exe") }) -join ';'
    Remove-Item "$env:USERPROFILE\.bun" -Recurse -Force -ErrorAction SilentlyContinue
    $null = Invoke-Programa powershell.exe '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', 'src-tauri/installer/motores.ps1', 'buscar', "`"$env:TEMP\motores.ini`""
    $quedan = Get-Content "$env:TEMP\motores.ini" | Where-Object { $_ -match '^ruta=.' }
    if ($quedan) { throw "Todavia queda un motor: $quedan" }
}

Probar 'Sin internet' { Test-Instalacion `
    -Instalador $sinInternet `
    -InstallerArgs @('/S', '/FONDOS=1') `
    -MotorRuta "$dir\node.exe" `
    -Presentes ($base + $opcionales + $fondos + 'node.exe' + 'licencias\node-LICENSE.txt') `
    -Ausentes @('bun.exe') `
    -Registro @{ Motor = 'incluido'; Copilot = '1'; Mermaid = '1'; Fondos = '1' } `
    -Captura 'entrega/captura-sin-internet.png' }
Probar 'Desinstalar tras el de sin internet' { Desinstalar-Y-Comprobar }

Probar 'Con la ruta indicada' {
    $prueba = @{
        MotorRuta = "$aparte\node.exe"
        Presentes = $base + $opcionales
        Ausentes = 'node.exe', 'bun.exe', $fondos
        Registro = @{ Motor = 'node'; Ruta = "$aparte\node.exe" }
        Captura = 'entrega/captura-ruta.png'
    }
    Test-Instalacion @prueba -InstallerArgs @('/S', "/MOTOR_RUTA=`"$aparte\node.exe`"")
    # Al instalar encima sin decir nada, la recuerda.
    Test-Instalacion @prueba -InstallerArgs @('/S')
    Desinstalar-Y-Comprobar
}

Probar 'Instalando Bun' {
    $bun = "$env:USERPROFILE\.bun\bin\bun.exe"
    Test-Instalacion `
        -InstallerArgs @('/S', '/MOTOR=bun', '/FONDOS=1') `
        -MotorRuta $bun `
        -Presentes ($base + $opcionales + $fondos) `
        -Ausentes @('node.exe', 'bun.exe') `
        -Registro @{ Motor = 'bun'; Copilot = '1'; Mermaid = '1'; Fondos = '1' } `
        -Captura 'entrega/captura-bun.png'
    Desinstalar-Y-Comprobar
    if (-not (Test-Path $bun)) { throw 'Desinstalar Obsidium ha quitado Bun' }
}

Probar 'Instalando Node' {
    $node = "$env:ProgramFiles\nodejs\node.exe"
    Test-Instalacion `
        -InstallerArgs @('/S', '/MOTOR=node') `
        -MotorRuta $node `
        -Presentes ($base + $opcionales) `
        -Ausentes @('node.exe', 'bun.exe', $fondos) `
        -Registro @{ Motor = 'node'; Fondos = '0' } `
        -Captura 'entrega/captura-node.png'
    # El motor elegido desaparece: Obsidium debe seguir con el otro.
    Remove-Item $node
    $app = Start-Process "$dir\obsidium.exe" -PassThru
    try {
        for ($i = 0; $i -lt 60 -and -not $otro; $i++) {
            Start-Sleep 1
            $otro = Get-CimInstance Win32_Process -Filter "Name='bun.exe'" | Where-Object { $_.CommandLine -like '*--type=extensionHost*' }
        }
        if (-not $otro) { throw 'Sin el Node elegido no uso Bun' }
    } finally { Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue; Start-Sleep 2 }
    Desinstalar-Y-Comprobar
}

if ($script:fallos) { exit 1 }
