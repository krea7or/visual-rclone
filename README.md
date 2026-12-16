# Visual Rclone

Interfaz de escritorio para [rclone](https://rclone.org) en macOS y Windows.

![icono](app-icon.png)

## Qué hace

- **Remotos**: asistente para crear, editar, probar y eliminar remotos. Los formularios se
  generan a partir de `config/providers`, así que admite todos los tipos de rclone, incluido el
  inicio de sesión en el navegador (OAuth) de Google Drive, OneDrive, Dropbox y otros.
- **Explorador** de dos paneles (equipo local y remotos): copiar y mover con botones o
  arrastrando (Alt/⌥ mueve), crear carpetas, renombrar, eliminar y ver el espacio libre. Con
  «Preguntarme» (en Ajustes), los archivos que arrastras y ya existen en el destino se deciden
  antes de empezar, y las carpetas que ya existen se fusionan dejando sus conflictos para decidir.
- **Tareas** guardadas (copiar, sincronizar, mover) con filtros. Al copiar o mover se elige qué
  hacer con lo que ya existe en el destino: sobrescribirlo si cambió, no sobrescribirlo nunca,
  solo si el origen es más reciente o **preguntarme**. Con «Preguntarme» se copia todo lo nuevo y
  los archivos que ya existen y son distintos quedan como conflictos: puedes decidir (sobrescribir,
  conservar el del destino o conservar ambos) mientras la tarea sigue o al terminar. Antes de sincronizar o mover se
  muestra una vista previa real (`rclone --dry-run`) con lo que se copiará y lo que se borrará.
- **Archivos con error**: cuando un archivo falla (el hash o el tamaño no coincide al terminar de
  copiarlo, cambió mientras se copiaba, falta permiso, el destino está lleno, error de red…), la
  ejecución guarda la lista y la causa de cada uno. En Transferencias o en la tarea, «N archivos con
  error» abre una ventana que los agrupa por causa, explica qué pasó y qué hacer, y permite
  **reintentar** (vuelve a transferirlos desde el origen; rclone comprueba el hash al terminar),
  **verificar** (los compara con el origen sin cambiar nada, por hash o byte a byte) o **ignorar**.
  Cada reintento o verificación aparece en Transferencias y su resultado vuelve a la lista. Lo mismo
  sirve para las diferencias de una comparación y para las copias del explorador. Nada se hace
  solo: rclone ya reintenta cada tarea tres veces, y lo que quede lo decides tú. Una nueva
  ejecución de la misma tarea (o la misma copia del explorador) sustituye la lista anterior.
- **SharePoint y OneDrive para empresas**: SharePoint modifica los documentos de Office al recibirlos
  (les añade metadatos), así que su tamaño y su hash nunca coinciden con el original. Cuando el origen
  o el destino es un remoto OneDrive que no es personal, esos archivos (`.docx`, `.xlsx`, `.pptx`…, y
  también los formatos antiguos `.doc`, `.xls`, `.ppt`…, además de Visio, Publisher, Project y los
  mensajes de Outlook `.msg`) aparecen aparte: una comparación los lista como «Modificados por
  SharePoint» sin contarlos como diferencias, verificarlos solo comprueba que estén en el destino y
  reintentarlos los copia sin comprobar tamaño ni hash (`--ignore-size --ignore-checksum`), para que
  rclone no descarte la copia.
  Las tareas de copiar, sincronizar o mover tienen además la opción «Copiar los archivos de Office sin
  comprobar el tamaño ni el hash» (se ofrece cuando un lado es SharePoint): la tarea copia primero todo
  lo demás con todas las comprobaciones y después, en una segunda pasada con los mismos filtros, solo
  los archivos de Office comparando la fecha, así que no se vuelven a subir en cada ejecución.
- **Programación**: cada cierto tiempo, cada día o algunos días a una hora. Si la app estaba
  cerrada a esa hora, la tarea se ejecuta al abrirla.
- **Transferencias** en vivo: progreso, velocidad, tiempo restante, detener, historial y límite
  de ancho de banda.
- **Montajes**: un remoto como carpeta o unidad del sistema. En macOS funciona sin instalar nada
  (NFS); con macFUSE o FUSE-T también por FUSE. En Windows necesita [WinFsp](https://winfsp.dev).
- **Barra de menús / bandeja**: la app sigue funcionando con la ventana cerrada, ejecuta tareas
  desde el menú, avisa al terminar y puede abrirse al iniciar sesión.
- **Registro** de rclone con filtros y búsqueda.

## Cómo funciona

La app es un proyecto [Tauri 2](https://tauri.app) (núcleo en Rust e interfaz en React +
TypeScript). Al abrirse arranca `rclone rcd` como proceso hijo, escuchando solo en `127.0.0.1`,
en un puerto libre y con usuario y contraseña aleatorios en cada arranque (pasados por variables
de entorno, no por la línea de órdenes). Toda la interfaz habla con rclone a través del núcleo
Rust, de modo que las credenciales nunca llegan al WebView y los secretos de `rclone.conf` no
salen del backend.

Usa el mismo `rclone.conf` que rclone en la terminal, salvo que elijas otro en Ajustes.

```
src/                     Interfaz (React + TS)
  api/                   Cliente del backend, llamadas rc y tipos
  app/store.tsx          Estado global: rclone, remotos, trabajos, avisos
  components/            Piezas comunes (modales, selector de ubicación, barra de estado)
  features/              Una carpeta por pantalla
src-tauri/src/
  rclone.rs              Ciclo de vida de `rclone rcd`, registro y llamadas rc
  commands.rs            Todas las operaciones del backend (`dispatch`)
  jobs.rs                Registro y seguimiento de trabajos asíncronos
  tasks.rs               Tareas guardadas y vista previa con --dry-run
  conflicts.rs           Conflictos de «Preguntarme»: búsqueda con --dry-run y resolución
  issues.rs              Archivos con error: clasificación, reintentos y verificaciones
  scheduler.rs           Cálculo de cuándo toca una tarea programada
  mounts.rs              Montajes guardados y requisitos FUSE/NFS/WinFsp
  tray.rs                Icono en la barra de menús / bandeja
  bridge.rs              Puente HTTP solo para desarrollo
scripts/
  fetch-rclone.mjs       Descarga y verifica el rclone que va dentro del instalador
  make-icons.py          Dibuja el icono de la app y el de la barra de menús
```

Los datos de la app (ajustes, tareas, montajes e historial) se guardan como JSON en la carpeta de
configuración de la app: `~/Library/Application Support/com.visualrclone.app` en macOS y
`%APPDATA%\com.visualrclone.app` en Windows.

## Desarrollo

Requisitos: Node 20+, Rust estable y rclone instalado (`brew install rclone` o
`winget install Rclone.Rclone`). En Windows, además, las
[dependencias de Tauri](https://tauri.app/start/prerequisites/) (WebView2 y las Build Tools de C++).

```bash
npm install
npm run tauri dev
```

Para probar sin tocar tu `rclone.conf`, apunta rclone a otro archivo:

```bash
RCLONE_CONFIG=/ruta/a/prueba.conf npm run tauri dev
```

Para abrir la interfaz también en un navegador normal (http://localhost:1420) contra el backend
real, arranca con el puente de desarrollo. Solo existe en compilaciones debug y solo acepta
peticiones de ese origen:

```bash
VR_DEV_BRIDGE=1 npm run tauri dev
```

Comprobaciones:

```bash
npm run typecheck
cargo test --manifest-path src-tauri/Cargo.toml
```

## Instaladores

El instalador lleva dentro el rclone oficial, en la versión fijada en `package.json`
(`config.rcloneVersion`). Primero se descarga y se verifica con el `SHA256SUMS` de rclone.org,
y luego se empaqueta:

```bash
npm run fetch-rclone
npm run package
```

Para una prueba rápida con el rclone que ya tienes instalado: `npm run fetch-rclone -- --local`.

En GitHub, el flujo `.github/workflows/release.yml` compila `.dmg` para Apple Silicon e Intel, y
`.msi` y `.exe` para Windows, y los adjunta a un borrador de release. Se lanza a mano desde `main`
con la versión, que debe coincidir con la de `package.json`, `src-tauri/tauri.conf.json` y
`src-tauri/Cargo.toml`:

```bash
gh workflow run release.yml -f version=0.2.3
```

(o desde la pestaña Actions → Release → Run workflow). Al publicar el borrador se crea la etiqueta
`v0.2.3`. Lanzarlo desde `main`, y no con una etiqueta, permite reutilizar la caché de Rust de la
release anterior: GitHub no comparte cachés entre etiquetas. Sin certificados, los instaladores no van firmados: macOS pedirá abrirlos con clic
derecho → Abrir y Windows mostrará SmartScreen. Para firmarlos, define los secretos indicados en
el flujo.

## Licencias

rclone es software libre bajo licencia MIT (© Nick Craig-Wood y colaboradores) y se distribuye
sin modificar dentro del instalador.
