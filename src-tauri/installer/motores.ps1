# Lo usa el instalador, y GitHub Actions para reunir los fondos. Solo ASCII: Windows PowerShell 5.1 lo lee sin BOM.
#   buscar <ini> [exe]       apunta en <ini> el Node y el Bun del equipo que sirven, o la version del que se quedo viejo;
#                            <exe> es uno que indica el usuario y va antes que los demas
#   instalar <ini> node|bun  instala el oficial, fuera de Obsidium, y vuelve a buscar
#   fondos <carpeta>         descarga los fondos animados del chat
param([string]$Accion, [string]$Destino, [string]$Extra)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
# Si el instalador se abre desde PowerShell 7 se heredan sus modulos, que aqui no funcionan.
$env:PSModulePath = "$PSHOME\Modules"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

# Las versiones minimas son las mismas que en crates/exthost.
$motores = [ordered]@{
    node = @{ Minima = [version]'22.12.0'; Carpetas = @("$env:ProgramFiles\nodejs") }
    bun  = @{ Minima = [version]'1.5.0'; Carpetas = @("$env:BUN_INSTALL\bin", "$env:USERPROFILE\.bun\bin") }
}

function Get-Verificado([string]$Url, [string]$Archivo, [string]$Sha256) {
    # Un corte de la red o del servidor suele durar segundos.
    foreach ($espera in 2, 5, 15, 0) {
        try { (New-Object Net.WebClient).DownloadFile($Url, $Archivo); break } catch {
            if (-not $espera) { throw "No se pudo descargar ${Url}: $($_.Exception.GetBaseException().Message)" }
            Start-Sleep $espera
        }
    }
    $huella = (Get-FileHash $Archivo -Algorithm SHA256).Hash
    if ($huella -ne $Sha256) { Remove-Item $Archivo; throw "$Url no es el archivo esperado (SHA-256 $huella)" }
}

function Write-Motores([string]$Exe) {
    $propia = if ($Exe) { Split-Path $Exe }
    # Tambien el PATH del registro: el de este proceso es de antes de instalar nada.
    $path = @($env:PATH) + ('Machine', 'User' | ForEach-Object { [Environment]::GetEnvironmentVariable('Path', $_) })
    $ini = foreach ($nombre in $motores.Keys) {
        $datos = $motores[$nombre]
        $ruta = $version = $vieja = ''
        foreach ($carpeta in @($propia) + (($path -join ';') -split ';') + $datos.Carpetas | Select-Object -Unique) {
            try {
                if (-not $carpeta) { continue }
                $candidato = [IO.Path]::Combine($carpeta.Trim('"'), "$nombre.exe")
                if (-not [IO.Path]::IsPathRooted($candidato) -or -not [IO.File]::Exists($candidato)) { continue }
                $arquitectura, $numero = "$(& $candidato -p "process.arch+' '+process.versions.$nombre")".Trim() -split ' '
                if ($arquitectura -ne 'x64') { continue }
                if ([version]($numero -replace '-.*') -ge $datos.Minima) { $ruta = $candidato; $version = $numero; break }
                if (-not $vieja) { $vieja = $numero }
            } catch { continue }
        }
        "[$nombre]", "ruta=$ruta", "version=$version", "vieja=$vieja"
    }
    [IO.File]::WriteAllLines($Destino, [string[]]$ini, [Text.Encoding]::Unicode)
}

function Install-Motor([string]$Motor) {
    $temporal = Join-Path ([IO.Path]::GetTempPath()) "obsidium-$Motor-$PID"
    New-Item -ItemType Directory -Force $temporal | Out-Null
    try {
        if ($Motor -eq 'node') {
            $msi = "$temporal\node.msi"
            Get-Verificado 'https://nodejs.org/dist/v24.22.3/node-v24.22.3-x64.msi' $msi '4a1ab5bdec5434bae58efae6c3e5077a011f6f1e76d2b47b7b10af043f7db545'
            # Con /passive es Windows quien pide el permiso de administrador y ensena el avance.
            $codigo = (Start-Process "$env:SystemRoot\System32\msiexec.exe" "/i `"$msi`" /passive /norestart" -Wait -PassThru).ExitCode
            if ($codigo -notin 0, 3010) { throw "El instalador de Node.js termino con codigo $codigo" }
        } else {
            $script = "$temporal\install.ps1"
            Get-Verificado 'https://raw.githubusercontent.com/oven-sh/bun/bun-v1.5.0/src/runtime/cli/install.ps1' $script '11195a540a5e7ce6c6992e044b8c0dde17dbb254448098a24d21dd878c796daa'
            # Sin `2>&1`: PowerShell 5.1 tomaria por un error el avance que escribe curl y cortaria la instalacion.
            $salida = & $script -Version '1.5.0' | Out-String
        }
        Write-Motores
        if (-not (Select-String -LiteralPath $Destino -Pattern "^ruta=.+\\$Motor\.exe$" -Quiet)) { throw "$Motor no quedo instalado. $salida" }
    } finally {
        Remove-Item $temporal -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Get-Fondos {
    New-Item -ItemType Directory -Force $Destino | Out-Null
    $origen = 'https://raw.githubusercontent.com/microsoft/vscode/b0a88f1ae0e77a6c2f8c67a67ff4f514ab307a97/src/vs/sessions/services/chatBackground/browser/media'
    $huellas = @{
        'koi-dark.webp'         = '7b167d92678b3f523c8da815e1c8cef228e3ef53e0261aad899fd9593e959af8'
        'koi-dark-static.webp'  = 'f32768b33afc395762eeaa71da17465f92f841d653772e9846178c1cd8d8255b'
        'koi-light.webp'        = 'd28e6d2281283c26d59bd90c5b144b43bef4cdb171d659fe36d1d89f45071d95'
        'koi-light-static.webp' = '0a1072bd6cdea724d99b6864105bca4237d3ca3b2659ea5a1ec45647713467ce'
    }
    foreach ($nombre in $huellas.Keys) { Get-Verificado "$origen/$nombre" (Join-Path $Destino $nombre) $huellas[$nombre] }
}

try {
    switch ($Accion) {
        'buscar' { Write-Motores $Extra }
        'instalar' { Install-Motor $Extra }
        'fondos' { Get-Fondos }
        default { throw "Accion desconocida: $Accion" }
    }
} catch {
    [IO.File]::WriteAllText("$env:TEMP\obsidium-instalador.log", "$_")
    Write-Host $_
    exit 2
}
