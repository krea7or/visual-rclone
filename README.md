# Visual Rclone

Interfaz de escritorio para [rclone](https://rclone.org) en macOS y Windows.

La app es un proyecto [Tauri 2](https://tauri.app) con interfaz en React + TypeScript. Arranca
`rclone rcd` como proceso hijo, escuchando solo en `127.0.0.1` con usuario y contraseña
aleatorios en cada arranque, y le habla por su API HTTP (`rc`).

## Desarrollo

Requisitos: Node 20+, Rust estable y rclone instalado (`brew install rclone` o `winget install Rclone.Rclone`).

```bash
npm install
npm run tauri dev
```

Para abrir la interfaz también en un navegador normal (http://localhost:1420) contra el
backend real, arranca con el puente de desarrollo (solo existe en compilaciones debug):

```bash
VR_DEV_BRIDGE=1 npm run tauri dev
```

Para probar sin tocar tu `rclone.conf`, apunta rclone a otro archivo:

```bash
RCLONE_CONFIG=/ruta/a/prueba.conf npm run tauri dev
```

## Estructura

```
src/                  Interfaz (React + TS)
  api/                Cliente del backend y tipos
  app/store.tsx       Estado global: estado de rclone, remotos, avisos
  features/           Una carpeta por pantalla
src-tauri/src/
  rclone.rs           Ciclo de vida de `rclone rcd`, registro y llamadas rc
  commands.rs         Todas las operaciones del backend (`dispatch`)
  bridge.rs           Puente HTTP solo para desarrollo
```
