# Actualizaciones de esta versión de Muelle

Este documento describe los cambios hechos a Muelle sobre la versión 0.1.29 del
proyecto original. Para cada uno explica qué problema resuelve, cómo se
resolvió, por qué se eligió esa solución y cómo se comprobó.

Persiguen tres objetivos:

1. **Experiencia coherente.** El menú Inicio de Windows no encajaba con el
   dock; ahora Muelle tiene su propio menú, con dos estilos.
2. **Consumo mínimo de memoria.** El dock vive en segundo plano todo el día,
   así que cada megabyte cuenta en equipos con poca RAM.
3. **Rendimiento medible.** No se optimiza nada a ciegas: el dock, la barra
   superior, la isla y el menú Inicio se pueden medir y controlar desde
   scripts, y cada mejora se apoya en números.

Todas las cifras son de la versión de pruebas (`cargo build`, sin
optimizaciones) en una pantalla de 1920×1080 al 100 %. La versión optimizada
(`--release`) es más rápida en todos los casos.

---

## Índice

1. [Menú Inicio propio: Launchpad y Panel](#1-menú-inicio-propio-launchpad-y-panel)
2. [Reducción de memoria](#2-reducción-de-memoria)
3. [Métricas de memoria](#3-métricas-de-memoria)
4. [Canal de pruebas](#4-canal-de-pruebas)
5. [Rendimiento de la barra superior](#5-rendimiento-de-la-barra-superior)
6. [Benchmarks e historial de rendimiento](#6-benchmarks-e-historial-de-rendimiento)
7. [Resultados medidos](#7-resultados-medidos)
8. [Decisiones descartadas y por qué](#8-decisiones-descartadas-y-por-qué)
9. [Trabajo pendiente](#9-trabajo-pendiente)
10. [Archivos modificados y añadidos](#10-archivos-modificados-y-añadidos)

---

## 1. Menú Inicio propio: Launchpad y Panel

### Motivo

Muelle oculta la barra de tareas y la sustituye por un dock de estilo macOS,
pero la tecla Windows seguía abriendo el menú Inicio nativo. Su diseño, sus
animaciones y su colocación no tienen relación con el dock: la experiencia se
rompía justo en la acción más frecuente del escritorio.

### Solución

Muelle tiene ahora un menú Inicio propio, dibujado con el mismo motor que el
dock (Windows.UI.Composition, Direct2D y DirectWrite) y con su mismo tema. Se
elige en **Configuración → Menú Inicio**:

| Estilo | Descripción |
|---|---|
| **Windows** (predeterminado) | El menú de siempre. Muelle no intercepta nada. |
| **Launchpad** | A pantalla completa, como el Launchpad de macOS: rejilla de apps paginada, búsqueda arriba y puntos de página encima del dock. |
| **Panel** | Compacto (560×660), sobre el botón Inicio del dock: búsqueda, lista "Todas las apps" con desplazamiento y pie con el usuario, el Explorador y Configuración. |

Funciones comunes:

- **Búsqueda sin acentos ni mayúsculas.** "configuracion" encuentra
  "Configuración". Los resultados se ordenan por relevancia: primero los
  nombres que empiezan por la búsqueda, luego los que tienen una palabra que
  empieza por ella y por último los que la contienen.
- **Teclado completo.** Flechas, RePág/AvPág, Inicio/Fin, Intro para abrir,
  Retroceso (también Ctrl+Retroceso) y Esc: la primera vez borra la búsqueda y
  la segunda cierra el menú.
- **Ratón.** Clic para abrir, rueda para cambiar de página o desplazar la lista,
  y clic en una zona vacía del Launchpad para cerrarlo.

### Cómo funciona

- **La tecla Windows** (`apps/dock/src/start_key.rs`). Un gancho de teclado de
  bajo nivel (`WH_KEYBOARD_LL`) detecta cuándo se pulsa y suelta la tecla
  Windows sola. En ese caso se traga la pulsación y envía en su lugar una tecla
  sin asignar (0xE8) y luego la liberación. Windows interpreta eso como una
  combinación, no como una pulsación suelta, y no abre su menú. **Los atajos
  siguen funcionando** (Win+E, Win+D, Win+L…), porque cualquier otra tecla
  pulsada mientras se mantiene Windows anula la intercepción. **Ctrl+Esc sigue
  abriendo el menú nativo**, como salida de emergencia. El gancho solo existe
  mientras está elegido un estilo propio.
- **El catálogo de apps** (`crates/muelle-shell/src/apps_list.rs`). Se lee la
  carpeta virtual *AppsFolder*, la misma fuente que usa el menú Inicio de
  Windows, de modo que aparecen tanto las apps de escritorio como las de la
  Tienda. Se descartan desinstaladores, archivos léame, notas de versión y
  enlaces web. La lectura tarda entre 50 y 500 ms, así que se hace en un hilo
  aparte. Se hace por adelantado (la primera apertura es instantánea) y se
  repite si la lista tiene más de 30 s, para que aparezcan las apps instaladas
  entretanto.
- **Los iconos** se cargan de forma asíncrona con el cargador del dock: nunca
  bloquean la interfaz y aparecen en cuanto están listos.
- **La configuración** se guarda en la clave `startMenu` de `config.json`
  (`"windows"`, `"launchpad"` o `"panel"`). Un valor desconocido equivale a
  `"windows"`, de modo que un archivo de configuración futuro nunca rompe una
  versión anterior.
- **La traducción** de los textos nuevos ("Buscar", "Todas las apps", "Sin
  resultados" y las opciones de Configuración) está disponible en los 9
  idiomas de Muelle.

---

## 2. Reducción de memoria

### 2.1 Iconos al tamaño que realmente se dibuja

**Problema.** Cada icono se guardaba en memoria a 256×256 píxeles sin comprimir
(256 KB), aunque el dock lo dibujaba a 24 px en reposo y a unos 96 px con el
aumento. El 85 % de esos píxeles no se usaba nunca.

**Solución** (`apps/dock/src/assets.rs`, `crates/muelle-shell/src/icons.rs`).
La caché en disco sigue a 256 px, por calidad y para no invalidarla. Al
cargarlo, el hilo de trabajo reduce cada icono al tamaño más grande con que se
dibuja en la pantalla actual: el del aumento o el del menú Inicio, el mayor de
los dos, redondeado al siguiente múltiplo de 32. Con la configuración actual
son 96 px.

- La reducción promedia el área que cubre cada píxel nuevo. Es un filtro exacto
  para píxeles con alfa premultiplicado: no produce halos ni bordes oscuros.
- Se hace en el hilo de trabajo, así que el hilo de la interfaz nunca tiene en
  memoria los píxeles a tamaño completo.
- Si cambian el tamaño del aumento o la escala de pantalla, los iconos se
  recargan desde la caché de disco (menos de 1 ms cada uno). Mientras llegan se
  siguen viendo los anteriores, así que no hay parpadeo.

**Resultado.** Los 16 iconos del dock ocupan **576 KB en lugar de 4 MB**, 7
veces menos.

### 2.2 Liberación de la memoria del menú Inicio

**Problema.** Al recorrer el Launchpad se cargaban todos sus iconos (~130).
Las versiones dibujadas y los píxeles originales se quedaban en memoria para
siempre, aunque el menú no se volviera a abrir: unos 5 MB.

**Solución** (`apps/dock/src/app/start.rs`). Al cerrar el menú se programa un
temporizador de 30 segundos:

- Si el menú se reabre antes, todo sigue en memoria y abre al instante.
- Si no, se liberan los iconos dibujados del menú y los píxeles de las apps que
  el dock no muestra, y se pide a Windows que recupere la memoria física.

La regla de qué iconos conserva el dock vive en un único método compartido
(`retain_dock_icons`), de modo que el dock y el menú no pueden divergir.

**Resultado.** Tras cerrar el Launchpad, la memoria de iconos vuelve de
**141 iconos (5 MB) a 16 iconos (576 KB)**.

---

## 3. Métricas de memoria

### Motivo

Sin datos no se puede reducir la memoria: el Administrador de tareas muestra
una sola cifra y no distingue entre el código de Muelle, los gráficos de
Windows y la memoria que el sistema ya recuperó.

### Solución

- **Muestras periódicas** (`apps/dock/src/app/memory.rs`). Cada minuto, y en
  cada evento relevante (inicio, menú abierto, cerrado, liberado), el dock
  añade una fila a `%LOCALAPPDATA%\Muelle\memoria.csv` con estas columnas:

  | Columna | Qué mide |
  |---|---|
  | `privada_mb` | Memoria comprometida exclusiva del proceso: la cifra principal. |
  | `ram_fisica_mb`, `pico_ram_fisica_mb` | Memoria física en uso ahora y su máximo. |
  | `rust_mb`, `rust_pico_mb`, `asignaciones` | Memoria del propio código de Muelle (ver más abajo). |
  | `hilos`, `handles`, `gdi`, `user` | Recursos del sistema. Si crecen sin parar, hay una fuga. |
  | `iconos`, `iconos_kb`, `lado_icono_px` | Iconos en memoria, lo que ocupan y el tamaño al que se guardan. |
  | `assets_dock`, `iconos_inicio` | Elementos dibujados del dock y del menú Inicio. |
  | `visuales_dock`, `visuales_barra` | Elementos gráficos en pantalla. Un número que crece sin cambios visibles es una fuga de visuales. |

- **El coste es despreciable.** Una muestra tarda menos de un milisegundo y la
  escribe el hilo del registro, no el de la interfaz, así que la interfaz nunca
  espera al disco. El archivo rota al llegar a 1 MB (unos 4 días de muestras).
- **Se puede configurar.** La variable de entorno `MUELLE_MEMORIA_SEGUNDOS`
  cambia el intervalo; con 0 se desactiva.
- **Contador de memoria de Rust** (`apps/dock/src/heap.rs`). Un asignador
  global envuelve al del sistema y cuenta los bytes vivos, el pico y el número
  de asignaciones, con tres operaciones atómicas por asignación. Gracias a él
  se sabe qué parte de la memoria es de Muelle y qué parte es de Windows.
- **Informe** (`scripts/memory-report.ps1`). Resume el CSV: mínimo, media,
  máximo, último valor y **crecimiento por hora** de cada columna (una subida
  constante indica una fuga), y lista las filas de cada evento.

### Hallazgo clave

El código Rust de Muelle ocupa solo **0.8 MB**. El resto de la memoria privada
(~33 MB en reposo) pertenece a los gráficos de Windows: Direct3D, Direct2D,
DirectWrite y el compositor. Por eso, las próximas reducciones de memoria deben
venir de **crear menos superficies gráficas**, no de compactar estructuras de
datos de Rust.

---

## 4. Canal de pruebas

### Motivo

Windows impide que otro proceso maneje las ventanas del dock simulando teclado
o ratón: el aislamiento de privilegios de la interfaz (UIPI) y las reglas de
foco lo bloquean. Por eso era imposible probar el menú Inicio, la barra o la
isla de forma automática y repetible: cada prueba dependía de que una persona
pulsara teclas.

### Solución

El dock incluye un canal de pruebas (`apps/dock/src/app/probe.rs` y
`apps/dock/src/menubar/probe.rs`):

- **Desactivado por defecto.** Solo existe si el dock arranca con la variable
  `MUELLE_PRUEBAS=1`. En uso normal no se crea ni el hilo ni la tubería.
- **Seguro.** Es una tubería con nombre local (`\\.\pipe\muelle-pruebas`) que
  rechaza clientes remotos y que, con los permisos por defecto de Windows, solo
  puede abrir el usuario actual.
- **Fiel al uso real.** Cada orden se ejecuta en el hilo de la interfaz por el
  mismo camino que la entrada real (los mismos eventos que recibe la ventana
  del menú, el mismo `click` de la barra), así que lo que se prueba es lo que
  usa el usuario.
- **Respuestas legibles.** Cada orden responde con el estado resultante, una
  línea `clave=valor` por dato, fácil de leer por una persona o un script.

| Área | Órdenes |
|---|---|
| Menú Inicio | `estado`, `inicio`, `estilo launchpad\|panel\|windows`, `escribir <texto>`, `tecla <nombre>`, `rueda <delta>`, `clic <x> <y>`, `liberar` |
| Dock | `dock`, `dock medir [n]`, `dock recomponer [n]` |
| Barra superior | `barra`, `barra clic <zona>`, `barra medir [n] [redibujo]`, `barra perfil` |
| Isla | `isla`, `isla abrir musica\|uso`, `isla cerrar` |
| Memoria | `memoria`, `limpiar` |

`ayuda` lista todas las órdenes con su descripción.

### Uso

```powershell
# Inicia el dock con el canal activo y abre el Launchpad
./scripts/muelle-pruebas.ps1 -Start inicio

# Busca, navega y cierra
./scripts/muelle-pruebas.ps1 'escribir conf' 'tecla abajo' 'tecla esc' 'tecla esc'

# Barra superior e isla
./scripts/muelle-pruebas.ps1 barra 'isla abrir uso' 'isla cerrar'
```

---

## 5. Rendimiento de la barra superior

### Problema

El canal de pruebas destapó el problema más grave encontrado: **actualizar la
barra superior sin que cambiara nada tardaba 23 ms y hacía 1 887
asignaciones**, más que un fotograma completo (16.7 ms a 60 Hz) y en el hilo de
la interfaz.

La barra se actualiza en cada cambio de ventana activa, cambio de volumen,
cambio de canción y cada minuto. Esos 23 ms se notaban como pequeños tirones en
las animaciones.

### Diagnóstico

La orden `barra perfil` mide por separado cada fuente de datos que consulta una
actualización:

```
procesos_ia: mediana_us=11211 asignaciones=929.0   ← el 95 % del coste
apariencia:  mediana_us=12    asignaciones=0.0
idioma:      mediana_us=13    asignaciones=2.0
reloj:       mediana_us=5     asignaciones=6.0
(el resto, 0–4 µs)
```

`procesos_ia` recorre **todos los procesos del sistema** para saber si Claude,
Codex, Gemini u OpenCode están abiertos y mostrar su uso en la isla. Había tres
defectos:

1. **Se hacía dos veces por actualización**: una para la barra y otra, justo
   después, en el monitor de uso.
2. **Creaba 2 cadenas de texto por proceso**: convertía el nombre de UTF-16 a
   `String` y luego a minúsculas. Con ~300 procesos, eran cientos de
   asignaciones.
3. **Se hacía en el hilo de la interfaz**, aunque el resultado casi nunca
   cambia de un segundo a otro.

### Solución

En `apps/dock/src/usage/clients.rs`:

1. **Comparación sin asignaciones.** Los nombres se comparan directamente sobre
   el UTF-16 que da Windows, sin distinguir mayúsculas y sin crear ningún
   texto. Una prueba unitaria cubre las mayúsculas, los nombres parecidos y los
   caracteres no ASCII.
2. **Lectura compartida.** Una única lectura sirve a todas las consultas
   durante 2 segundos, así que la barra y el monitor de uso ya no repiten el
   recorrido.
3. **Renovación en segundo plano.** Cuando la lectura caduca, se devuelve al
   instante la anterior y un hilo de fondo hace el recorrido nuevo. Si el
   resultado cambió (por ejemplo, se abrió Claude), avisa a la barra con el
   mensaje que ya usaba para el uso de IA, y la barra se redibuja. **El hilo de
   la interfaz nunca vuelve a esperar a ese recorrido**; solo la primera
   consulta, al arrancar, lo hace en el momento.

### Resultado

| Barra superior | Antes | Después | Mejora |
|---|---|---|---|
| Actualizar (mediana) | 23 166 µs | **46–86 µs** | ~300× |
| Actualizar (p95) | 25 397 µs | **126 µs** | ~200× |
| Asignaciones por actualización | 1 887 | **10** | 190× |
| Redibujo completo | 26 767 µs | **3 307 µs** | 8× |

---

## 6. Benchmarks e historial de rendimiento

### Motivo

Una optimización sin medición puede ser un empeoramiento. Hacía falta una forma
repetible de medir y de comparar una versión con otra.

### Solución

- **Medición de fotogramas** (`apps/dock/src/bench.rs`). Mide cada fotograma y
  da la media, la mediana, el percentil 95 y el máximo en microsegundos, las
  asignaciones por fotograma y los bytes que quedan vivos después. Esta última
  cifra debería ser 0; si no lo es, algo se está acumulando.
- **Benchmarks integrados**:
  - `dock medir`: simula el ratón recorriendo el dock de punta a punta con el
    aumento activo.
  - `dock recomponer`: reconstruye el dock completo, como al abrir o cerrar una
    app.
  - `barra medir`: actualiza la barra; con `redibujo`, la redibuja desde cero.
- **Batería completa** (`scripts/muelle-benchmark.ps1`). Mide el dock, la
  barra, el menú Inicio (abrir, paginar, buscar, cerrar) y la memoria, y añade
  los resultados a `%LOCALAPPDATA%\Muelle\rendimiento.csv` con una etiqueta:

  ```powershell
  ./scripts/muelle-benchmark.ps1 -Start -Label antes
  # ... cambios en el código ...
  ./scripts/muelle-benchmark.ps1 -Label despues -Compare antes
  ```

  Con `-Compare`, muestra el porcentaje de cambio de cada medida frente a la
  etiqueta indicada.

---

## 7. Resultados medidos

![Rendimiento de la barra superior, antes y después](docs/graficas/rendimiento.svg)

![Uso de RAM del dock, antes y después](docs/graficas/memoria.svg)

Las gráficas se generan con `python scripts/graficas.py`. Cada panel tiene su
propia escala, porque milisegundos, asignaciones y megabytes no son
comparables entre sí.

### Memoria

| Medida | Antes | Después |
|---|---|---|
| RAM privada del dock en reposo | ~40–55 MB | **~31–35 MB** |
| Iconos del dock en memoria | 4 MB | **576 KB** |
| Iconos tras usar el Launchpad | 5 MB, sin liberarse nunca | **576 KB**, 30 s después de cerrarlo |
| Memoria del código Rust | (no se medía) | **0.8 MB** |

### Rendimiento

| Operación | Mediana | Asignaciones |
|---|---|---|
| Fotograma del aumento del dock | 50 µs | 2.3 |
| Recomposición completa del dock | 3.7 ms | 98 |
| Actualización de la barra | 46–86 µs | 10 |
| Redibujo completo de la barra | 3.3 ms | 28 |
| Abrir el menú Inicio (ida y vuelta del canal) | 128 ms | — |
| Paginar o buscar en el menú Inicio | 8–16 ms | — |

### Estabilidad (sin fugas)

- **8 ciclos** de abrir el Launchpad, recorrer todas sus páginas, cerrarlo y
  liberar: handles (~980), objetos GDI (43) y memoria privada (48–57 MB)
  estables, sin tendencia a subir.
- **La isla, abierta y cerrada**, vuelve siempre al mismo número de visuales
  (27).
- **Ráfagas de redibujos de la barra**: la memoria privada sube hasta una
  meseta de ~71 MB y no crece más en rondas siguientes. **No es una fuga**: es
  la reserva interna de Direct3D, que recupera las superficies al presentar el
  siguiente fotograma, y solo aparece con decenas de redibujos en el mismo
  instante. Con redibujos espaciados, como en el uso real, la memoria no sube.

### Calidad

- `cargo clippy --all-targets` sin avisos.
- **263 pruebas del dock y 92 de `muelle-shell` pasan.** Incluyen las nuevas,
  que cubren:
  - la reducción de imágenes;
  - el tamaño de los iconos y su recarga;
  - la escritura y rotación del CSV;
  - el reconocimiento de procesos;
  - el contador de memoria;
  - los nombres de teclas del canal;
  - la búsqueda del menú.

---

## 8. Decisiones descartadas y por qué

- **Compartir un único cliente HTTP** entre el tiempo y el uso de IA. Se
  propuso al principio, pero el código original ya crea los clientes para cada
  consulta y los libera al terminar, a propósito: cada cliente mantiene un hilo
  propio. Compartirlo lo dejaría vivo todo el tiempo y **aumentaría** la
  memoria en reposo.
- **Reducir también la caché de iconos en disco.** Mantenerla a 256 px permite
  cambiar el tamaño del aumento sin volver a pedir los iconos al shell (de 10 a
  250 ms por app) y no invalida las cachés existentes. Lo que se reduce es la
  copia en memoria, que es lo que cuenta.
- **Medir la memoria de vídeo por proceso.** Se probó
  `IDXGIAdapter3::QueryVideoMemoryInfo`, pero en este equipo siempre devuelve 0
  porque Windows no atribuye las superficies del compositor al proceso. Se
  eliminó la columna para no mostrar una cifra engañosa.
- **Liberar el menú Inicio en cuanto se cierra.** Obligaría a recargar los
  iconos en cada apertura, con un parpadeo visible. Los 30 segundos de gracia
  mantienen la apertura instantánea en el uso habitual (abrir, cerrar y volver
  a abrir).

---

## 9. Trabajo pendiente

1. **Cierre por corrupción de memoria.** El 3 de diciembre de 2026 a las 21:49
   el dock se cerró con el código `0xC0000374` (corrupción del heap). Es la
   prioridad: un dock que se cierra no es un producto premium, por rápido que
   sea.
2. **Recomposición del dock** (3.7 ms y 98 asignaciones). Es el siguiente
   candidato de rendimiento, porque ocurre al abrir y cerrar apps.
3. **Compilación optimizada.** `lto = true` con `codegen-units = 1` agota la
   memoria de equipos modestos al compilar. Se propone `lto = "thin"`, con un
   binario prácticamente igual. Después hay que repetir todas las mediciones
   con la versión optimizada.
4. **Menos superficies gráficas.** Como el 97 % de la memoria es de los
   gráficos de Windows, la siguiente reducción importante consiste en reutilizar
   superficies en lugar de crear nuevas en cada redibujo.

---

## 10. Archivos modificados y añadidos

### Nuevos

| Archivo | Función |
|---|---|
| `apps/dock/src/start_menu.rs` | Vista del menú Inicio (Launchpad y Panel). |
| `apps/dock/src/start_key.rs` | Intercepción de la tecla Windows. |
| `apps/dock/src/app/start.rs` | Estado del menú en el dock: catálogo, iconos y liberación. |
| `crates/muelle-shell/src/apps_list.rs` | Lista de apps instaladas (AppsFolder). |
| `apps/dock/src/app/memory.rs` | Métricas de memoria (`memoria.csv`). |
| `apps/dock/src/heap.rs` | Asignador que cuenta la memoria de Rust. |
| `apps/dock/src/bench.rs` | Medición de fotogramas. |
| `apps/dock/src/app/probe.rs` | Canal de pruebas: menú Inicio, dock y memoria. |
| `apps/dock/src/menubar/probe.rs` | Canal de pruebas: barra superior e isla. |
| `scripts/muelle-pruebas.ps1` | Envía órdenes al canal de pruebas. |
| `scripts/muelle-benchmark.ps1` | Batería de benchmarks con historial y comparación. |
| `scripts/memory-report.ps1` | Informe de `memoria.csv`. |
| `scripts/graficas.py`, `docs/graficas/*.svg` | Gráficas de antes y después (se adaptan al modo claro u oscuro). |

### Modificados

| Archivo | Cambio |
|---|---|
| `crates/muelle-config/src/lib.rs` | Opción `startMenu` (`StartMenuStyle`). |
| `crates/muelle-shell/src/icons.rs` | `IconImage::shrunk_to`: reducción por promedio de área. |
| `crates/muelle-shell/src/log.rs` | Escritura de tablas CSV en el hilo del registro. |
| `apps/dock/src/assets.rs` | Iconos guardados al tamaño dibujado; medida de su huella. |
| `apps/dock/src/app/assets.rs` | Cálculo del tamaño de icono; `retain_dock_icons`. |
| `apps/dock/src/usage/clients.rs` | Recorrido de procesos sin asignaciones, compartido y en segundo plano. |
| `apps/dock/src/usage/monitor.rs` | Registro de la ventana que recibe los avisos de cambio. |
| `apps/dock/src/gfx.rs` | `count_visuals` para detectar fugas de visuales. |
| `apps/dock/src/app/events.rs`, `lifecycle.rs`, `menus.rs`, `preferences.rs` | Conexión del menú Inicio, las métricas y el canal de pruebas. |
| `apps/dock/src/strings*.rs` | Textos del menú Inicio en 9 idiomas. |
| `apps/settings/src/App.tsx`, `config.ts`, `i18n/*.json` | Selector del menú Inicio en Configuración. |
| `apps/dock/Cargo.toml` | Funciones de `windows` necesarias (`ProcessStatus`, `Pipes`). |
