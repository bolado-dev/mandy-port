# Plan de optimización de VIctory para GTA VI (RTX 4060 8 GB)

Plan de trabajo para quien optimice este fork (personas o agentes de IA). Reúne lo medido, investigado y decidido hasta el 1 de diciembre de 2026 en el PC de referencia (RTX 4060 8 GB, Ryzen 7 5800X), y lo aprovechable del código de otros tres forks.

---

## 0. Cómo usar este documento

1. **Léelo entero antes de tocar nada.** Las tareas dependen unas de otras: la fase 0 decide el orden real del resto.
2. **Trabaja fase a fase y tarea a tarea.** Cada tarea tiene un identificador (`D1`, `C3`, `T1`…). Úsalo en commits, en el registro de resultados y al hablar con el usuario.
3. **Un cambio por medición.** Cada cambio va detrás de una variable `VICTORY_*` que por defecto lo deja apagado. Solo pasa a encendido por defecto cuando cumple los criterios del apartado 4.
4. **Mide antes y después con el protocolo del apartado 4.** No des por buena una mejora con una sola pasada.
5. **Anota cada resultado** en `CLAUDE.md` y en la tabla del apartado 15: cifra, fecha, commit y configuración.
5b. **Obligatorio (proyecto colaborativo): [task-status.md](task-status.md).** Antes de empezar una tarea, márcala `en curso` con tu nombre, fecha y rama, y sube ese cambio en un commit propio antes de escribir código. Al terminar o al parar, actualiza su fila con el estado y el resultado medido. No empieces una tarea que otra persona tiene `en curso`. Las reglas completas están al principio de ese documento.
6. **Las rutas de archivo de este documento son de otros forks** (apartado 3). En tu fork busca el equivalente por nombre de módulo, función o variable. No asumas que existe igual.
7. **Pregunta al usuario antes de** borrar datos (carpetas `run-*`, cachés), tocar ajustes del sistema (BIOS, registro, panel de NVIDIA) o lanzar pruebas de más de 30 minutos.
8. **Si una hipótesis de este documento resulta falsa al medir, dilo y sigue con la siguiente.** Las estimaciones de ahorro son orientativas, no objetivos que haya que forzar.

### 0.1 Ahorro de tokens (sin perder precisión ni rendimiento)

El plan completo puede costar entre 500 y 2.000 millones de tokens de entrada si se trabaja con contextos grandes. Cada acción vuelve a leer todo el contexto, y en esta sesión se han visto ~415.000 tokens en una sola llamada. Estas reglas lo reducen 3-5 veces **sin tocar la calidad del trabajo**. Ninguna rebaja el esfuerzo de razonamiento ni recorta información que haga falta para decidir.

1. **Una sesión por tarea o por grupo pequeño de tareas.**
   - Antes de cerrar, guarda el estado en `CLAUDE.md` (sección «Estado del plan»): tarea en curso, qué se cambió, cifras medidas, siguiente paso y variables `VICTORY_*` nuevas.
   - Después, `/clear` o sesión nueva. La siguiente empieza leyendo ese estado y **solo la sección del plan que toca**, no el documento entero.
   - No esperes a la compactación automática con contextos enormes: corta tú en los límites de tarea, donde no se pierde nada.
2. **`CLAUDE.md` corto y vivo.** Se carga en cada turno. Mueve el historial largo (mediciones antiguas, experimentos descartados) a `docs/historial.md` y deja en `CLAUDE.md` solo lo vigente: configuración actual, reglas, estado del plan y cifras base. Pide permiso al usuario antes de reorganizarlo y no borres datos: muévelos.
3. **Los registros nunca entran enteros al contexto.**
   - Crea una vez un script de resumen, por ejemplo `tools/resumen-pasada.ps1` o `.py`, que lea la carpeta `run-*` de una pasada y saque **una línea o un JSON pequeño** con las métricas del protocolo (apartado 4): mediana, p90, % de GPU, preparación, grabación por hilo, espera del relay, VRAM, texturas rehechas por minuto, cola y caídas.
   - Para investigar algo concreto, filtra (`Select-String`, `grep`) y limita las líneas (`Select-Object -First 40`).
   - Ningún dato se pierde: el registro completo sigue en disco.
4. **Compilación con salida filtrada:** solo errores y avisos nuevos, por ejemplo `cargo build --release --message-format=short 2>&1 | Select-String -Pattern '^(error|warning)' -Context 0,3`. Si falla, lee solo el bloque del error.
5. **Pruebas largas en segundo plano y sin sondear.** Lanza las pasadas en segundo plano y espera el aviso de fin. No mires el registro cada pocos segundos.
6. **Leer archivos grandes por partes.** `host.rs` (~360 KB), `emit/lower.rs` (~900 KB), `draw.rs` o `indirect.rs` no se leen enteros: busca primero (función, variable, comentario) y lee solo el rango que importa.
7. **Agentes auxiliares con modelo más barato solo para tareas mecánicas:**
   - buscar en el código de otros forks dónde está algo;
   - resumir registros;
   - contar o clasificar eventos;
   - comparar dos pasadas con el script de resumen.

   Usa Sonnet para buscar y entender código, y Haiku para contar o extraer cifras de registros. **El diseño, el código difícil (M2, R4, ganchos del motor, sincronización) y las decisiones se quedan en el modelo principal**, con el esfuerzo de razonamiento de siempre. Comprueba en el código o en una pasada cualquier hallazgo de un agente que vaya a decidir un cambio.
8. **Llamadas independientes en paralelo** en un mismo turno (varias búsquedas, varias lecturas): menos turnos significa menos relecturas del contexto.
9. **Scripts reutilizables en vez de comandos largos repetidos:**
   - `tools/medir.ps1 <config> <n>`: lanza N pasadas y escribe el resumen;
   - `tools/comparar.ps1 <a> <b>`: tabla A/B con las métricas del apartado 4.

   Escribirlos una vez ahorra miles de tokens a lo largo del plan.
10. **Lo que NO se recorta:**
    - el número de pasadas del protocolo;
    - la verificación de cada cambio;
    - el esfuerzo de razonamiento en tareas difíciles;
    - la lectura del código que vas a modificar.

    Ahorrar ahí sale más caro: un error repetido cuesta más tokens que hacerlo bien a la primera.

---

## 1. Línea base (lo medido hasta el 30/11)

### 1.1 Equipo y configuración
- Ryzen 7 5800X (8 núcleos Zen 3), 32 GB de RAM, RTX 4060 8 GB con PCIe 4.0 x8, Windows 11, D3D12.
- Resizable BAR activado y `TdrDelay=8`, los dos desde el 30/11 a las 04:00.
- Perfil Series S. DLSS a escala 0,5 en algunas pasadas. Generación de frames x2 disponible, pero inestable.
- Mejor configuración: **`texlate`**.
  - Heap de 32 bits servido en su sitio desde un heap L0.
  - `POOL_BITS`, `COPY_AHEAD=3`, `WC_NO_BACK` y `WC_READBACK` (solo los 81 buffers `CpuReadBack` se copian de vuelta).
  - Arreglos de texturas `ROOM_SAMPLED`, `LRU_DRAWN_AGE` y `TILES_TAIL_ALWAYS`, y `LATE_LAND` (adelanta la señal del fence en el relay; no tiene que ver con texturas).
  - `ZERO_COPY` apagado.
  - Solo es estable con `VICTORY_SUBMIT_STATS=1`.

### 1.2 Frame
- **Mediana 87,9 ms (11,4 fps), p90 103,9 ms.** GPU ocupada el 77 %, unos 68 ms.
- Trabajan en paralelo cuatro carriles:

| Carril | ms por frame | Notas |
|---|---|---|
| Cada uno de los 5 hilos de grabación | ~57 | ~10.800 llamadas a ~5,3 µs (pasada `pq-dlss`) |
| Preparación (hilo de envío) | 38,8 | mejor pasada, 14:34 |
| Copia de vuelta (relay) | ~41 | ~34 de ellos esperando a la GPU; 22 MB por frame |
| GPU | ~68 ocupada | ~20 ms parada, repartidos en huecos |

**Preparación (38,8 ms):**
- vaciado final 13,4, de los que 10,7 son 925 refrescos por frame de la reserva #1 para ~4 MB;
- consultas de escritura 7,7;
- instantáneas 4,4;
- rellenos 3,4;
- bucle 2,7;
- texturas 2,6 (otra medición: 7,4 ms y 17,2 MB por frame en el paso «textures»);
- resto 4,6.

**Grabación** (pasada `prof`, 16:59, con perfilador; frame de 103,8 ms): 229 ms de llamadas por frame sumando los hilos.
- `ExecuteIndirect`: 132,8 ms (34,8 µs por llamada, unas 3.800 llamadas).
- `Dispatch`: 47,3 ms.
- `DispatchMesh`: 19,8 ms.
- Construcción de tablas (`table-make`):
  - `ExecuteIndirect` 49,65, `Dispatch` 20,6, `DispatchMesh` 7,9, unos 78 ms en total.
  - En otra medición, unos 110 ms por frame sumando los hilos del juego.
- 21.251 tablas por frame. De ellas, 11.355 pasan del límite de 1.000.000 descriptores de NVIDIA y 8.830 tienen CBV alineados a 16 bytes (D3D12 exige 256).

**Memoria escrita por la CPU (~97 MB por frame):**
- pool #367: 36 MB (guardas);
- arena #3: 29 MB (write-watch);
- heap de 32 bits #8: 21 MB (guardas);
- ventanas de la reserva #1: 10 MB.
- La CPU lee de vuelta menos de 1 MB por frame, de los 81 buffers `CpuReadBack`.
- #367 y #3 son write-combined: la CPU nunca los lee.
- #367 tiene unas 28.400 páginas de 64 KiB (~1,8 GB), de las que unas 24.000 están mapeadas en dos direcciones (aliasing por fases). Cada frame solo toca unos 40 MB del pool.

**Pruebas clave:**
- **Copia cero con ReBAR:** mediana de 74-81 ms (frente a 120-132 de la base de entonces), pero **colgó la GPU en 2 de 5 pasadas**. Causas: los alias del #367, y que el relay leía memoria GPU_UPLOAD desde la CPU.
- **Opción A (arena y heap de 32 bits en L0, es decir, en la RAM):** la preparación bajó de 106 a 81,5 ms, pero las listas del juego en la GPU pasaron de 95 a 140 ms, porque la GPU lee por PCIe. Solo se conservó el heap de 32 bits.
- **`PORT_CONSTANTS`:** −25 MB por frame, pero +30-35 ms de GPU.
- **Recortar preparación ya no baja el frame.** `RESERVE_QUIET` quitó 9 ms de preparación y el frame no se movió («ahora manda la tarjeta», GPU al 81-83 %). Con DLSS a 0,5 la GPU bajó al 64-77 % y el frame tampoco bajó: hay una cadena de esperas.

### 1.3 VRAM y texturas
- **Presupuesto DXGI:** 7.076-7.189 MB de 8.188.
- **Censo del 26/11 (pasada tx-base1): 6.113 MB usados de 7.091.**
  - copias de texturas del juego 2.992;
  - texturas de la capa (render targets, gemelas) 1.322;
  - copias de buffers del juego en la tarjeta 678;
  - pool de tiles 320;
  - **~800 sin atribuir**;
  - ~980 libres.
- **Fuera de la VRAM, en la RAM y leído por PCIe:** 834 ventanas (~3,4 GB), ~3.900 buffers pequeños (~280 MB) y el heap de 32 bits (185 MB). Moverlos a la VRAM fue peor (314 y 201 ms frente a 192).
- **El fork no usa ninguna API de residencia** (`MakeResident`, `Evict`, `SetResidencyPriority`). El 28/11, por encima del presupuesto, la GPU tardaba unos 70 ms más por frame.
- **Expulsión:**
  - Las marcas de uso no ven las texturas leídas a través de tablas: 59.000 de 80.000.
  - Antes de los arreglos se rehacían 948-1.331 texturas por minuto.
  - Con los tres arreglos de `texlate` más `UNSLOT` (que `texlate` no incluye): 0 vaciados forzados y 752 rehechas por minuto. Sin `UNSLOT` no hay cifra.
- **Cola de subida (30/11):** 600-960 huecos esperando. El más antiguo llevaba 2.300 frames, unos 4 minutos.
  - Presupuesto de subida: `TEXTURE_STEADY` 48 MB o 12 ms por frame, ×3 en atasco; los huecos sin muestrear, 4 MB por frame.
- **T2 (`VICTORY_TEXTURE_USE=1`):**
  - el mundo aparece a los 53-54 s en vez de 68-82;
  - los popping pasan de 13-30 s a 0,2-0,3 s de mediana;
  - **cuesta +12 ms de GPU por frame, sin explicar**.
- **`TEXTURE_NO_WAIT=1`:** lo que no ha llegado se dibuja negro o vacío. Las «miniaturas» de respaldo se intentaron el 26/11 y no funcionaron.
- **Niveles bajo demanda (tiles por mip):** encendidos desde el 28/11. El fork para NVIDIA los apagó porque la vegetación parpadeaba.
- **Generación de frames:** el ajuste guardado recortaba el sitio de texturas al 80 %. El 29/11 eso disparó la cola de 5.898 a 23.600.
- **Shaders y pipelines:** el 98-99 % está listo antes del primer frame del mundo; la biblioteca de pipelines (261 MB) carga en 1,1-1,6 s. `cache-fx`: unos 26.000 shaders, 227.000 archivos, 8 GB.

### 1.4 Estabilidad
- **Device lost 887A0004/5 en ~1 de cada 6 pasadas el 28/11:** un shader leía la cola de mips de una textura cuyos tiles se habían devuelto. Arreglado con `TILES_OUTLIVE` (0 en 9 pasadas).
- **Sin `SUBMIT_STATS=1`:** la tarjeta se pierde a los 2-3 minutos. Se sospecha una carrera; **sin resolver**.
- **Generación de frames:** un bloqueo con `ASYNC_SUBMIT` (arreglado en 4bff7ee5 con una cola de present aparte), y un device removed el 30/11 a las 19:43 **sin resolver**.
- **Copia cero:** cuelgues en 2 de 5 pasadas («parada con 18 envíos pendientes»).
- **Otros device lost:** THIN (2 de 2), pq-tex, dlss-q y una pasada con todas las funciones.
- **Prueba de `zc-pool` del 30/11 a las 18:33:** el pool nunca entró en copia cero («zero copy active» no aparece en el registro). Causa sin encontrar.

---

## 2. Diagnóstico: los cuellos de botella

| # | Cuello de botella | Coste | Causa de fondo |
|---|---|---|---|
| H1 | Emular la memoria unificada | ~30-40 ms de preparación | Hay que averiguar qué cambió en ~97 MB por frame; copiar es barato (~100 MB en 15 ms) |
| H2 | Alias del #367 | Bloquea la copia cero | ReBAR da una sola dirección de CPU por trozo de VRAM |
| H3 | Construir tablas de descriptores en cada llamada | ~57 ms por hilo; ~78-110 ms de tablas por frame | Límite de 1 M en NVIDIA, CBV de 16 bytes, descriptores en formato AMD |
| H4 | GPU | ~68 ms | Sin desglose. Sospechosos: ondas de 64 hilos plegadas, paginación de VRAM, `WATER_LIGHT`, comparaciones en GPU, lecturas por PCIe, T2 (+12 ms) |
| H5 | Esperas | ~20 ms de GPU parada; 34 ms de espera en el relay | Envíos que llegan tarde, 2.355 recortes de argumentos de `ExecuteIndirect` por frame (cada uno entre dos esperas completas), esperas repetidas del juego, 30 envíos por frame, un solo frame en vuelo |
| H6 | Texturas inestables | 752-1.331 rehechas por minuto; cola de 600-960 | Marcas de uso ciegas a las lecturas por tablas; destilado en CPU en el hilo de envío; tope de 48 MB por frame; sin respaldo de mip (se ve negro) |
| H7 | VRAM | ~800 MB sin atribuir; sin residencia | Falta contabilidad; Windows puede bajar a la RAM cualquier heap |
| H8 | Estabilidad | Carrera sin `SUBMIT_STATS`; generación de frames; alias | Ver 1.4 |

**Principio rector: hacer que el juego se comporte como un juego de PC.** Un juego de PC sabe qué escribe y dónde:
- texturas estáticas en VRAM, subidas una sola vez;
- datos de cada frame en anillos con rangos conocidos, o directamente en VRAM con ReBAR;
- lectura de vuelta por heaps de readback con 2-3 frames de retraso;
- alias solo para memoria temporal de la GPU;
- descriptores creados una vez.

VIctory tiene que recuperar esa información desde fuera, por cuatro vías:
- la frontera de la API, que ya intercepta;
- ganchos en funciones del motor, que ya se hacen en `descriptor_sites.rs` de xmem;
- marcas puestas desde el shader;
- la ubicación de cada bloque de memoria según los atributos con que lo pide el juego.

---

## 3. Referencias (código de otros forks)

Clones superficiales usados en el análisis (públicos):
- **VIctory-NVIDIA:** `https://github.com/trustno1-coder/VIctory-NVIDIA`, HEAD `5fabb46`. Es el más relevante.
  - fxceless se rebasó sobre su commit `959dcaf` el 27/11, y según su README eso hizo el frame «about half» en escenas cargadas (RTX 4070).
  - VIctory-NVIDIA, a su vez, se movió sobre `readmet3xt-lab/foxhound` el 26/11.
- **fxceless:** `https://github.com/fxceless/victory-fork`, HEAD `597e8fa`.
- **VIctory-xmem (Linux + AMD + RADV parcheado):** `https://github.com/lobomfz/VIctory-xmem`, HEAD `37bb30f`.
  - Unos 44 fps a 1080p en Series X con una RX 9070 XT y un 5950X, sin trazado de rayos.
  - Copia cero real, descriptores leídos en el shader, listas finas, hilo de envío propio.
  - **No tiene alternativa sin el RADV parcheado:** `um::require()` sale si falta.
- **Upstream:** `https://github.com/Marvisak/VIctory`.

Abreviaturas: **NV** = VIctory-NVIDIA, **FX** = fxceless, **XM** = xmem. Las rutas son relativas a `crates/victory-gpu/src` salvo que se diga otra cosa.

---

## 4. Protocolo de medición (obligatorio para cada tarea)

1. **Escena fija.** Empieza siempre desde la misma partida guardada (restaurada antes de cada pasada). Cada pasada dura 7 min y solo se miden los **últimos 90 s**, con Lucía quieta en la celda (el juego espera al jugador tras el aviso «Acércate a una compañera de celda»). Guarda una captura al final para confirmar la escena; si no es la celda, la pasada no cuenta.
2. **Arranque en caliente.** Los shaders y pipelines tienen que estar ya en caché.
3. **Pasadas (protocolo barato):**
   - **Filtrar un cambio: 2 pasadas** (una de base y otra con el cambio, en la misma sesión). La base se reutiliza mientras no cambie el ejecutable.
   - Si gana menos del 3 % o empeora: se descarta sin más pasadas.
   - **Para dejarlo encendido por defecto: 1 pasada más** (3 en total).
   - Métricas solo con un script de resumen (ver 0.1): nunca leer el log entero.
4. **Métricas por pasada:**
   - mediana y p90 del frame;
   - % de GPU ocupada y ms de GPU por frame;
   - ms de preparación;
   - ms por hilo de grabación;
   - espera del relay;
   - VRAM usada frente al presupuesto;
   - texturas rehechas por minuto y cola de texturas;
   - número de device lost o cuelgues.
5. **Criterio para dejar un cambio encendido por defecto:**
   - la mediana mejora un 2 % o más, o mejora la estabilidad o las texturas sin empeorar el frame;
   - el p90 no empeora más de un 3 %;
   - hay 0 caídas nuevas en las pasadas de prueba.

   Si es neutro y añade complejidad, se deja apagado.
6. **Estabilidad:** antes de cerrar una fase, **3 pasadas** con la configuración resultante y 0 caídas (las pasadas de medida de la fase también cuentan). DRED solo cuando haya una caída, para buscar la causa.
7. **Guarda los registros** de cada pasada en `run-<tarea>-<n>` y resume las cifras en el apartado 15. Vigila el espacio en disco: cada pasada ocupa del orden de cientos de MB.

---

## 5. Fase 0: Diagnóstico (hacer primero)

### D1. Mapa del linaje del fork
- **Objetivo:** saber qué tiene ya tu fork de NV, FX y XM.
- **Cómo:**
  - `git log` y `git merge-base` frente a NV `959dcaf` y `5fabb46`, y frente a FX `597e8fa`.
  - Lista de las variables `VICTORY_*` que existen en tu fork y en NV. Comprueba sobre todo: `RESIDENCY_PRIORITY`, `LAZY_COMPARE_MB`, `LAZY_NARROW`, `QUIET_WAITS`, `UAV_FOLD`, `WAIT_SHARE`, `PLACED_FILLS`, `CARD_ALL`, `TABLE_SAME`, `PORT_CBV`, `INDIRECT_MERGE`, `PRESENT_QUEUE`, `HELPER_PRIORITY`, `PASSES_HOT`, `STREAM_PRIORITY`, `WATER_LIGHT`, `CARD_AWAKE`, `WAVE_FOLDED_SKIP`, `LDS_BOUNDS`, `VIEW_GUARD`, `WINDOWS_SPARSE`, `WINDOWS_BAR_MB`, `WC_BAR`, `SLOT_EVICT`, `TEXTURE_SOFT_MB`, `DYNAMIC_SLOTS`, `TIMELINE`, `CARD_METER`.
- **Entrega:** una tabla en `CLAUDE.md` con «tarea → existe en mi fork / hay que portarla de NV, FX o XM / no aplica».
- **Nota:** si tu fork es anterior a la línea NV del 27/11, valora con el usuario rebasar antes de portar a mano. FX afirma ~2x con ese rebase.

### D2. Ruta crítica de un frame
- **Objetivo:** saber qué espera a qué en cada frame. Decide el orden de todo lo demás.
- **Cómo:**
  - Build de diagnóstico y `VICTORY_TIMELINE=<s>,<frames>,<archivo>`.
    - Ejemplo: `VICTORY_TIMELINE=90+150,3,timeline.json`.
    - En XM: `timeline.rs` y `timeline/report.rs`.
    - Si tu fork no lo tiene, pórtalo de NV o XM.
  - Genera el `.json` (formato Chrome/Perfetto) y el `.txt` con «la cadena de trabajo y esperas de la que sale cada present».
- **Entrega:**
  - Los dos archivos, más un resumen con los 5 eslabones que más pesan.
  - El `.json` se abre en cualquier visor de trazas compatible con Chrome/Perfetto.
- **Preguntas que debe responder:**
  - ¿Dónde caen los ~20 ms de GPU parada?
  - ¿Cuánto pesan los recortes de `ExecuteIndirect`?
  - ¿El primer envío llega tarde al empezar el frame?
  - ¿El `Present` bloquea el hilo de preparación?

### D3. Coste de GPU por pipeline o shader
- **Objetivo:** repartir los ~68 ms de GPU.
- **Cómo:**
  - `VICTORY_CARD_METER` (existe en NV y FX).
  - Además, una captura de GPU Trace con Nsight Graphics, usando su Shader Profiler, en la misma escena.
- **Entrega:** un top 20 de pipelines por ms y por frame. Para cada uno:
  - si es una onda de 64 hilos plegada o partida;
  - si lee memoria L0 (de la RAM);
  - si es un pase propio de la capa (comparaciones, recortes, rellenos, marcas de T2).

### D4. Contabilidad de la VRAM
- **Objetivo:** atribuir los ~800 MB que faltan y medir DLSS y la generación de frames.
- **Cómo:**
  - Contadores por categoría, como `VICTORY_MEMORY_CATEGORIES` de XM o el `procmem` y `VICTORY_CARD_BREAKDOWN` de NV.
  - Mide además:
    - el tamaño de la swapchain;
    - los heaps de descriptores;
    - el staging;
    - la biblioteca de pipelines;
    - los recursos de Streamline (DLSS y generación de frames), comparando `QueryVideoMemoryInfo` con DLSS y la generación de frames encendidos y apagados.
- **Entrega:** un censo completo, sumando el presupuesto.

### D5. Identidad y uso del pool #367
- **Objetivo:** decidir dónde vive el #367 y cómo resolver sus alias.
- **Cómo:**
  1. Arranca con el trazado de rayos apagado (`VICTORY_BVH_BUILDER=0` y `VICTORY_RT_NATIVE=0`, o lo equivalente en tu fork) y comprueba si el #367 desaparece o pierde los alias.
     - Hipótesis: es la arena del constructor de BVH. NV documenta «23.810 páginas, 1,5 GB en 25 arenas».
  2. Cuenta **las escrituras de la CPU por cada alias** (A, la principal, y B, la secundaria). Usa el manejador de guardas y apunta en qué vista cae cada fallo.
  3. Estima **cuántas veces lee la GPU cada byte** de los ~40 MB que toca por frame. Puede servir el contador de accesos de Nsight, o comparar el coste del pase con el pool en VRAM y en L0.
  4. Averigua por qué en la prueba `zc-pool` del 30/11 a las 18:33 el pool nunca entró en copia cero: su reserva no aparecía en el registro.
- **Entrega:** una tabla con escrituras por alias por frame, bytes leídos por la GPU y la decisión de diseño para M2.

### D6. Qué funciones del juego escriben la memoria de la GPU
- **Objetivo:** encontrar los anillos y repartidores del motor que conviene enganchar (M4 y M5).
- **Cómo:**
  - En el manejador de guardas y write-watch, registra la **dirección de la instrucción que escribe** (`ExceptionRecord->ExceptionAddress` en la guarda).
  - Agrupa por función: inicio aproximado o símbolo del exe si lo hay.
  - Saca un histograma de MB por frame por función y por zona (#367, #3, #8, reserva #1).
- **Entrega:** el top 10 de funciones escritoras con sus MB por frame y un volcado de unos 64 bytes alrededor de cada una, para buscarlas por patrón.

### D7. Métricas de texturas
- **Objetivo:** medir lo que de verdad pasa con las texturas, con dos contadores nuevos:
  - **expulsiones prematuras:** texturas soltadas que se vuelven a pedir en menos de 10 s (NV tiene «let go too soon», `resource::slot_evict_line`);
  - **subidas inútiles:** texturas subidas que nadie muestrea en los 10 s siguientes.
- **Además:** cuánto de la cola corresponde a huecos con lecturas por tablas y cuánto a streaming del juego todavía sin escribir.

### D8. Línea base de estabilidad
- 10 pasadas de 5 minutos con `texlate` y `SUBMIT_STATS=1`, y 5 pasadas sin `SUBMIT_STATS`, contando las caídas.
- Activa DRED (*breadcrumbs* y *page fault*) para que cada caída deje rastro.

---

## 6. Fase 1: Ajustes de configuración (bajo riesgo, poco código)

Cada uno se prueba solo, con el protocolo del apartado 4.

| ID | Cambio | Evidencia | Ganancia esperada |
|---|---|---|---|
| C1 | **Prioridad de residencia.** Portar `VICTORY_RESIDENCY_PRIORITY` de NV (`host.rs` ~519-545): `SetResidencyPriority(HIGH)` en render targets, profundidad y memoria UAV | NV, en una RTX 4060 Ti de 8 GB con un 5900X: «3,4 fps y 181 ms de GPU sin él, 14,9 fps y 2,3 ms con él». Riesgo: un portátil con 16 GB de RAM sufrió device removed; tú tienes 32 GB. `RESIDENCY_HIGH` (MAXIMUM) dio frames un 40 % más lentos: no usarlo | Potencialmente grande si hay paginación (ver D4) |
| C2 | Apagar `WATER_LIGHT` | NV: unos 15 ms de tarjeta en NVIDIA y bloques oscuros en el mar | hasta ~15 ms de GPU |
| C3 | Apagar `CARD_AWAKE` | NV: 17,4 frente a 19,0 fps en una 4070 Ti SUPER | ~5-8 % |
| C4 | Trazado de rayos apagado frente a encendido (`BVH_BUILDER`, `RT_NATIVE`) | Para saber cuánto cuesta y si arrastra los alias del #367 (D5) | por medir |
| C5 | **No recortar el sitio de texturas por la generación de frames.** Revisar el equivalente de `VICTORY_FRAMEGEN_ROOM_RESERVE` y el ajuste guardado | El 29/11 recortaba al 80 % y disparó la cola | estabilidad de texturas |
| C6 | **Sesgo de mips con DLSS:** comprobar si se aplica −log2(escala de render), por ejemplo −1 a 0,5 | No se encontró. Sin él, texturas borrosas | calidad visual |
| C7 | Niveles bajo demanda encendidos frente a apagados | NV los apagó por parpadeo de la vegetación (28/11) | estabilidad visual |
| C8 | Reserva para render targets: comprobar que es `min(3072, presupuesto/5)` (~1,4 GB) y que se libera si no crece | El 26/11 se reservaban 3 GB para 1,35 de uso | ~0,5-1,5 GB para texturas |
| C9 | Caché de shaders del driver: **pedir al usuario** que en el panel de NVIDIA ponga «Tamaño de la caché del sombreador» en 10 GB o sin límite | Biblioteca de 261 MB y unos 84.000 pipelines en NV | menos tirones tras actualizar el driver |
| C10 | Adoptar `RESERVE_QUIET` por defecto si sigue siendo estable | Medido: −9 ms de preparación | preparación |

---

## 7. Fase 2: Ports de bajo riesgo (de NV, FX y XM)

| ID | Qué portar | De dónde | Evidencia y nota |
|---|---|---|---|
| P1 | `LAZY_COMPARE_MB=64` y `LAZY_NARROW` | NV `host/lazy.rs` | Comparar el heap de constantes leía «2,2 GB por frame para encontrar ~2,6 MB»; `LAZY_NARROW` ahorra ~5,5 ms de planificación. Ataca también el `card_before` (12,9 ms el 30/11 a las 11:49) |
| P2 | `QUIET_WAITS`, `UAV_FOLD` y `WAIT_SHARE` | NV `draw.rs:575` y alrededores | «El juego espera tras cada pase de cómputo, a menudo dos o tres veces seguidas sin nada en medio» |
| P3 | `PLACED_FILLS` | NV `host/card_steps.rs:119` | En una RTX 3060, `waiting_flights` de 72 a 0,1 ms y mediana de 192,6 a 100,8 ms |
| P4 | `CARD_ALL`: cada copia con dos lados | NV | Parte del paquete que llevó su ruta de 15,7 a 17,4-18,4 fps |
| P5 | **Tamaño de heap para NVIDIA:** leer `OPTIONS19.MaxViewDescriptorHeapSize`, llevar todo índice fuera de rango a un hueco nulo («NVIDIA hung on a view index past the heap») y usar `VICTORY_DYNAMIC_SLOTS=393216` (máximo 524.288) | NV `descriptor/host.rs` ~3105-3300 | Tus 11.355 tablas por frame fuera del límite. FX usa 2^18 fijo. NV observa que el hueco más alto del juego ronda 720.000 |
| P6 | `TABLE_SAME=1` y deduplicación por lista (`fresh_tables`) | NV | No volver a recorrer entradas sin cambios |
| P7 | `PORT_CBV`: constantes leídas como bytes, con vista raw (16 B) o SRV raíz (4 B), sin copiar nada | NV y XM `port_cbv.rs` | Tus 8.830 tablas con CBV de 16 B; antes, unas 23.000 copias por frame (~9 MB). **Comprueba que funciona con el límite de 1 M**: en NV depende de las «raw twins» |
| P8 | `INDIRECT_MERGE`: juntar `ExecuteIndirect` de un solo registro seguidos | NV (estaba en prueba) | Parte de los 34,8 µs por llamada |
| P9 | `PRESENT_QUEUE` | NV `host.rs` ~15230 | «El driver de NVIDIA hace que `Present` vuelva cuando la tarjeta ha ejecutado el frame… el hilo que prepara… se quedaba quieto» |
| P10 | `HELPER_PRIORITY` y `PASSES_HOT` | NV | El peor frame pasó de 525 a 145 ms |
| P11 | **Prioridad del hilo de streaming del juego:** subirlo de «por debajo de normal» a «por encima de normal» | XM `xmem.rs` (`lift_thread`) y NV `VICTORY_STREAM_PRIORITY` | Carga de texturas más rápida |
| P12 | **Bloqueo de páginas de DirectStorage:** `PAGES` como RwLock separado de `PHYSICAL` | XM `crates/victory-hle/src/modules/xmem.rs:605` | «12.000 esperas de 1 a 170 ms en una carga de 90 s» |
| P13 | `VIEW_GUARD`: guardar juntas todas las vistas de una página | FX | «0,8 a 1,0 millones» de escrituras por otra vista dejaban copias desfasadas en 5 minutos |
| P14 | `WINDOWS_SPARSE` / `_DIRECT`: ventanas como recursos reservados con tiles de 64 KiB al primer envío no nulo | FX `src/sparse.rs` | Memoria compartida de 4,0-4,4 GB a ~2,0 GB. **Riesgo:** una escritura en un tile sin memoria se pierde, así que hay que mapear antes los tiles de los rangos de escritura declarados. Una primera versión que no lo hacía dio 114-200 ms por frame |

**No repetir:** `GPU_RO_SKIP` y los demás ports de foxhound ya se probaron sin ganancia (medianas 114-133 frente a una base de 127-131). Solo merece revisarlo si D1 muestra que la versión portada era incompleta.

---

## 8. Fase 3: Texturas y VRAM (estabilidad visual)

### T1. Marcar también las texturas leídas por tablas (la más importante)
- **Problema:** 59.000 de 80.000 lecturas pasan por tablas y no dejan marca. La expulsión cree que esas texturas no se usan.
- **Implementación A (CPU, conservadora, sin coste de GPU):** al construir o enlazar una tabla, la CPU ya recorre sus entradas. Marca cada hueco como «usado en el frame N».
  - Revisa qué cubre ya `LRU_DRAWN_AGE` y cubre lo que falte, sobre todo las tablas de `ExecuteIndirect` cuyos argumentos o tablas modifica la propia GPU.
- **Implementación B (GPU, exacta):** el shader traducido conoce el hueco que lee (base de la tabla más índice) y deja la marca. Ver T2.
- **Verificación:** con D7, las expulsiones prematuras bajan casi a 0; la cola de 600-960 baja; no aparecen huecos visibles vacíos «por falta de sitio».

### T2. Abaratar las marcas de uso en la GPU (T2 cuesta +12 ms)
- **Hipótesis:** cada hilo hace su propia escritura atómica.
- **Cambio:** marcar **una vez por onda y por recurso**. Se calcula el índice uniforme de la onda (o se recorren los índices distintos con `WaveReadLaneFirst`) y escribe un solo hilo. Además, se lee antes de escribir para no repetir escrituras sobre una marca ya puesta en el frame. Las marcas se guardan en un bitmap de un bit por hueco y por frame (o una época de 8 bits).
- **Objetivo:** pasar de +12 ms a 3 ms o menos. Medirlo con D3.

### T3. Respaldo de mip: nunca negro
- **Problema:** con `TEXTURE_NO_WAIT=1`, lo que falta se ve negro o vacío.
- **Cambio:** mantener por textura el «mip mínimo residente» y usarlo para limitar el nivel de detalle mientras el bueno no ha llegado:
  - con `ResourceMinLODClamp` en la vista, recreando la vista al cambiar de nivel;
  - o, mejor en bindless, con un buffer de mip mínimo por hueco que el shader traducido lee para aplicar `min LOD` al muestrear.
- **Requisito:** las colas de mips siempre residentes (`TILES_TAIL_ALWAYS`, ya en `texlate`) y conservar el arreglo `TILES_OUTLIVE`.
- **Verificación:** 0 huecos negros; la vegetación no parpadea (ver C7).

### T4. Seguir la residencia que decide el propio juego
- **Cambio:** una textura no se expulsa mientras el juego la mantenga: páginas mapeadas y descriptor vivo en su heap. Las señales llegan por la frontera de la API: liberaciones y remapeos de `xmem` (`XMemMapPhysicalPages`, `CopyPageMappingsBatchX`, frees) y sobrescrituras de huecos del heap. El LRU queda solo para la presión real.
- **Bajo presión:** soltar **primero el mip 0**, el nivel más grande, con los tiles por nivel, en vez de la textura entera. Se ve algo más borrosa, nunca vacía.

### T5. Destilado fuera del hilo de envío y por tiles
- **Cambio:**
  - Encender `HEAP_WORKER` (hilo propio de texturas, portado de FX) tras validarlo: medido p90 de 593 a 209 ms.
  - Destilar solo los tiles o páginas escritas, no la textura entera. NV avisa: «shortcut: a change detiles the whole texture».
  - Opcional: destilado en GPU (`VICTORY_GPU_DETILE` de NV, búfer lineal en VRAM de hasta 256 MiB).
- **Objetivo:** el paso de texturas de la preparación, de 7,4 ms a 2 ms o menos.

### T6. Presupuesto de subida adaptativo
- **Cambio:** si la cola es mayor de N y hay sitio en VRAM, subir el tope por frame por encima de 48 MB. Ojo: a 11 fps, 48 MB por frame son solo ~530 MB/s.
- **Nota:** NV recorta a 128 MiB por frame en PCs con 32 GB de RAM o menos. Mide antes de fijar una cifra.

### T7. Sin subidas especulativas cuando falta sitio
- Si el sitio libre es menor del 10 %, suspender los 4 MB por frame de huecos sin muestrear.

### T8. Contabilidad y tope de VRAM
- Con el censo de D4, fijar un tope duro con histéresis, por ejemplo 93 % / 88 % del presupuesto, contando también ReBAR (M1).
- No superar nunca el presupuesto: el 28/11 costó unos 70 ms por frame.

### T9. (Opcional) Sampler feedback o texturas virtuales con tiles
- **Antes:** buscar en el censo de shaders del juego instrucciones de sampler feedback. En el código de los forks no hay rastro de que GTA VI lo use.
- **Cambio:** si T1-T4 no bastan, demanda exacta por tile y mip, con `WriteSamplerFeedback` y mapas MinMip (la RTX 4060 lo soporta), o con muestreo con estado sobre los recursos con tiles.

---

## 9. Fase 4: Memoria unificada (estructural)

### M1. Ubicación por atributos, como un juego de PC
Al recibir cada petición de memoria (`XMemAlloc`, `XMemVirtualAlloc`, los mapeos de páginas), clasificarla por sus atributos: `0x400` write-combined, `0x200` sin caché, bits de acceso de GPU `0x800-0x40000`, `PAGE_GRAPHICS_*` y la clase `CpuReadBack`.

| Clase | Dónde | Cómo llega a la GPU |
|---|---|---|
| write-combined (la CPU solo escribe) que la GPU lee mucho | **VRAM con ReBAR** (`D3D12_HEAP_TYPE_GPU_UPLOAD`), en heaps de 1 GiB o menos | La CPU escribe directamente; sin detección ni copia |
| Con caché (la CPU lee) | RAM | Copias como ahora, con detección |
| `CpuReadBack` | La GPU la escribe en VRAM y la copia a un heap READBACK | Copia de la GPU y lectura por fence |
| Solo de GPU | VRAM normal (heap DEFAULT) | Sin acceso de CPU |
| Pequeña y leída poco por la GPU (heap de 32 bits) | L0 (RAM) | Lectura por PCIe; ya medido −5/−10 ms |

**Reglas medidas que hay que respetar:**
- Heaps GPU_UPLOAD de **1 GiB o menos**: uno de 1,5 GiB o más se sale de la VRAM y va entre 11 y 84 veces más lento.
- Direcciones por debajo de 40 bits.
- **La CPU nunca lee memoria GPU_UPLOAD**: lee a ~0,09 GB/s y esto colgaba el relay.
- ReBAR **cuenta** contra los 8 GB (T8).
- **No mapear tiles dentro de heaps abiertos desde una dirección**: «REMOVE THE DEVICE».
- Velocidades de referencia: la CPU escribe ~10-13 GB/s en VRAM por PCIe 4.0 x8 y la GPU la lee a ~272 GB/s. A 30 fps, el tráfico actual sería ~3 GB/s, sobrado.

### M2. Resolver los alias del #367
Según el resultado de D5:
- **Caso 1. La CPU solo escribe por una de las dos vistas.**
  - Esa vista va a VRAM con ReBAR en la dirección del juego.
  - Para la GPU, las dos direcciones apuntan al mismo heap con dos buffers colocados en el mismo desplazamiento.
  - La otra vista de la CPU queda sin acceso: si la toca, es un error que se registra.
- **Caso 2. La CPU escribe por las dos.**
  - Vista principal en VRAM. La secundaria, protegida contra escritura: cada fallo se maneja con un manejador vectorizado que **decodifica la instrucción** (VIctory ya tiene decodificador x86, `victory-loader/src/console_insn_decode.rs`), hace el store en la vista principal y avanza el RIP.
  - Viable si son pocas escrituras por frame: a 5-10 µs por fallo, 1.000 escrituras cuestan 5-10 ms.
- **Caso 3. La GPU lee poco esos ~40 MB por frame.**
  - Todo el #367 a la RAM como sección mapeada en las dos direcciones (`MapViewOfFile3` con placeholders), abierta en D3D12 con `OpenExistingHeapFromFileMapping`, que «no bloquea nada» y permite remapear vistas.
  - Los alias salen gratis, a cambio de lecturas por PCIe.
- **Si el #367 resulta ser la arena del BVH (D5):** con el trazado de rayos apagado puede desaparecer el problema. Decídelo con el usuario.

### M3. El relay no puede leer memoria GPU_UPLOAD ni write-combined
- Todo lo que la CPU deba leer viene por una copia de la GPU a READBACK (ya parcialmente con `WC_READBACK`).
- Comprueba también si el juego tolera recibir esos datos con 1-2 frames de retraso. En consola suele leerlos con latencia. Si lo tolera, la espera del relay (34 ms) sale del camino crítico.

### M4. Anillo del heap de 32 bits (#8): leer el cursor
- Con D6, localiza la función del motor que reparte el anillo.
- Engánchala (como `descriptor_sites.rs` de XM) para leer su cursor en cada envío: lo escrito va del cursor anterior al actual. Así sobran las guardas sobre sus 21 MB por frame.

### M5. Ganchos en los escritores calientes y copia a ciegas
- Para las 3 o 4 funciones del top de D6, enganchar y apuntar los rangos (dirección y tamaño) en una lista por envío.
- Para las zonas que cambian en todos los frames, **copiar a ciegas** sin comprobar nada: copiar es barato y detectar es caro.
- Mantener la vigilancia solo para lo que cambia poco.

### M6. Reserva #1
- 925 refrescos por frame para ~4 MB. Con `RESERVE_QUIET` (C10) o con M5, objetivo: 1 ms o menos.

---

## 10. Fase 5: Grabación de listas y descriptores (estructural)

### R1. Listas finas
- Copiar el diseño de XM `list/thin.rs`: «una llamada añade sus argumentos… a un flujo de palabras; hilos nuestros ejecutan el flujo». Se entregan cada 1.024 palabras a hasta 10 hilos traductores mientras el juego sigue grabando.
- **Objetivo:** que el tiempo de los hilos del juego dentro de nuestras funciones baje de ~57 a ~15 ms o menos.
- **Ojo:**
  - En las pruebas, THIN se cayó 2 de 2 veces. Busca la causa con DRED.
  - Respeta el orden y las dependencias entre listas.
  - Con 8 núcleos, limita los hilos traductores, por ejemplo a 4-6, y mide.

### R2. Hilo de envío propio
- Copiar XM `queue/behind.rs`: una sola línea ordenada para todas las colas, servida por un hilo propio.
  - `RUNS_MOST = 64` y `FRAMES_MOST`.
  - Los fences se completan tarde, nunca pronto.
  - Las lecturas de vuelta llaman antes a `drain`.
- **Ojo:** el 29/11, `ASYNC_SUBMIT` se bloqueaba con la generación de frames (arreglado en 4bff7ee5 con una cola de present aparte). Regresión obligatoria con la generación de frames encendida.

### R3. Recortes de argumentos de `ExecuteIndirect` agrupados
- **Problema:** 2.355 recortes por frame, «cada uno un dispatch entre dos esperas completas» (NV `draw.rs` ~530, `VICTORY_INDIRECT_BATCH`).
- **Copiar de XM:**
  - `indirect/batch.rs`: los argumentos de todas las ejecuciones entre dos puntos donde pueden cambiar se recortan juntos;
  - ventanas de hasta 64 registros (`WINDOW_MOST` en `draw.rs`);
  - reutilizar copias ya recortadas;
  - el buffer de recorte sigue legible hasta el siguiente recorte;
  - recorte en su sitio cuando los argumentos ya están en la memoria del juego («Renderer port 1»);
  - con Enhanced Barriers, barreras globales estrechas (`waits.rs` `precise()`).
- Hay una prueba de rendimiento en XM: `cargo test -p victory-gpu --release --lib indirect::bench -- --ignored --nocapture`.
- **Objetivo:** gran parte de los ~20 ms de GPU parada y del resto de `ExecuteIndirect` (~20,7 ms por hilo).

### R4. Descriptores leídos en el shader (el cambio grande)
**Diseño de XM:**
- La memoria de descriptores del juego guarda registros propios de 32 bytes: etiqueta `"vVIE"`, índice y generación, flags y una pista de hueco. Ver `descriptor.rs`.
- El shader traducido carga el registro desde la memoria del juego y lo decodifica (`victory-shader/src/emit/lower.rs`: `record_load`, `record_range`, `record_slot`, `record_handle`):
  - **buffers y CBV:** dirección y longitud, leídos como bytes;
  - **texturas y buffers tipados:** un hash con dos sondeos en una tabla de «sitios» de la GPU da un hueco canónico en `ResourceDescriptorHeap` (`records.rs` `Canon`, `RECORD_SLOTS = 2^20-1`).
- La CPU pasa la tabla como desplazamiento en constantes raíz y solo recorre las entradas para residencia y transiciones (`draw.rs` `record_tables`), con caché por época de lista.
- Las funciones del juego que copian registros están parcheadas para marcar huecos sucios (`victory-loader/src/descriptor_sites.rs`, «Renderer port #2»). Un hilo sincroniza (`port_journal.rs`).

**Adaptación a NVIDIA (nuevo; nadie lo ha hecho todavía):**
1. Huecos canónicos por debajo de ~600.000, para que quepan con los dinámicos dentro de `MaxViewDescriptorHeapSize`, probablemente 1.000.000 (compruébalo con P5). Sin el plano de «raw twins».
2. La GPU necesita leer los registros. No hace falta copia cero total: basta con una **copia en VRAM (GPU_UPLOAD) de los heaps de registros**, actualizada con los huecos sucios que marcan los parches, y la tabla de sitios en VRAM.
3. Los CBV se leen como bytes (P7). Ojo: «una lectura raw a través de una vista estructurada da ceros en NVIDIA». Usa vistas raw.
4. **Prototipo primero con una sola familia de shaders** (por ejemplo, los `Dispatch` de cómputo más frecuentes), comparando imagen y coste. Después, extender.

- **Objetivo:** la construcción de tablas (~19,5 ms por hilo, ~78-110 ms por frame en total) cerca de 0. Desaparecen las 11.355 tablas fuera del límite y las 8.830 con CBV de 16 B.
- **Coste a vigilar:** una carga de registro y dos sondeos por recurso y bloque, en GPU. Medir con D3.

### R5. Menos envíos y dos frames en vuelo
- De ~30 envíos por frame a ~8-10, juntando listas pero enviando pronto el primer bloque para que la GPU no espere al principio del frame.
- Permitir **2 frames en vuelo**: la CPU graba el N+1 mientras la GPU ejecuta el N. Cuesta un frame más de latencia y hay que coordinarlo con la generación de frames.
- **Objetivo:** que desaparezca la parada de la GPU al principio de cada frame.

---

## 11. Fase 6: GPU

### G1. Atacar el top 20 de D3, pipeline a pipeline
- **Ondas de 64 hilos:**
  - Si el shader no cruza mitades, que corra como 32 puras, como XM: las operaciones confinadas a una mitad van como wave32 y solo las que cruzan se intercambian por LDS (`emit/lower.rs` ~2411).
  - Si el plegado completo (NV `fold.rs`, «host lane `t`… runs console lanes `t` and `t + 32`», unas 2x de cálculo) es caro y no hace falta, añadirlo a `VICTORY_WAVE_FOLDED_SKIP`. Ejemplo: `lightAtlas` costaba 13-124 ms por frame en interiores.
- **Mantener `LDS_BOUNDS`:** «sin estos límites el frame rate se reducía a la mitad».
- **No encender `CODE_TABLE_AFTER`:** 76-224 ms de tarjeta en una 3080 Ti.

### G2. Quitar pases propios de la capa
Comparaciones y hash en la GPU (P1), rellenos (P3) y marcas de T2 (T2).

### G3. Lecturas por PCIe
- Revisar los pipelines que leen L0 (el heap de 32 bits, las ventanas en RAM, ~3,4 GB).
- Si un pipeline caro lee mucho de la RAM, valorar mover a VRAM solo los rangos calientes que lee.

### G4. Reescribir a mano los shaders más caros
- Solo si tras G1-G3 un shader concreto domina. Sustitución por hash del shader, con una versión nativa escrita a mano.

### G5. Escala de DLSS
- Con G1-G3 hechos, revisar si DLSS en «Rendimiento» (0,5) o «Equilibrado» da mejor equilibrio entre coste y calidad. Ojo: con DLSS a 0,5 la GPU bajó y el frame no; repetir tras R5.

---

## 12. Fase 7: Estabilidad

| ID | Problema | Qué hacer |
|---|---|---|
| S1 | Sin `SUBMIT_STATS=1` la tarjeta se pierde a los 2-3 min | `SUBMIT_STATS` probablemente cambia los tiempos y oculta una carrera. Con DRED (breadcrumbs y page faults) y la capa de depuración de D3D12 en una pasada corta, localizar el comando que falla. Revisar sincronización entre el hilo de envío, el relay y los fences |
| S2 | Device removed con la generación de frames (30/11 19:43) | Revisar el orden present/fences con Streamline y su VRAM (D4) |
| S3 | THIN se cae (2 de 2) | Necesario antes de R1 |
| S4 | Cuelgues con copia cero | Se resuelven con M2 y M3. Validar con 10 pasadas |
| S5 | Regresión de `TILES_OUTLIVE` | Mantenerlo y asegurar que T3 y T4 no devuelven tiles en uso |
| S6 | Índices fuera del heap en NVIDIA | Hueco nulo para todo índice fuera de rango (P5) |
| S7 | Protección contra TDR | `TdrDelay=8` ya está. Ningún paso de GPU debería superar ~2 s; trocear lo que se acerque |

---

## 13. Reglas y trampas conocidas (no romperlas)

- Nunca mapear tiles dentro de un heap abierto con `OpenExistingHeapFromAddress` o `FromFileMapping`: elimina el dispositivo.
- Mientras exista un heap abierto desde una dirección, el juego no puede usar `VirtualFree` ni `VirtualProtect` en esas páginas (error 87). Esto choca con las guardas.
- Nunca leer desde la CPU memoria GPU_UPLOAD ni write-combined.
- Heaps GPU_UPLOAD de 1 GiB o menos; direcciones del juego por debajo de 40 bits.
- NVIDIA se cuelga con un índice de vista fuera del heap: todo índice fuera de rango va al hueco nulo.
- En NVIDIA, una lectura raw a través de una vista estructurada da ceros: usar vistas raw.
- `f32tof16` redondea hacia cero en NVIDIA (NV `lower.rs` ~4376).
- No mezclar varios cambios sin medir. No subir a encendido por defecto lo que no pase el apartado 4.
- Pedir permiso antes de borrar registros de pasadas o cachés de shaders; no borrar nunca la caché en uso.

---

## 14. Ahorro esperado (estimaciones, no promesas)

| Fase | Contenido | Frame estimado | FPS reales |
|---|---|---|---|
| Hoy | `texlate` | 87,9 ms | ~11 |
| 0 | Medir (sin cambios) | 87,9 | ~11 |
| 1 | Ajustes (C1-C10) | ~70-80 | ~13-14 |
| 2 | Ports (P1-P14) | ~60-70 | ~14-17 |
| 3 | Texturas y VRAM (T1-T8) | ~55-65, sobre todo estabilidad visual | ~15-18 |
| 4 | Memoria unificada (M1-M6) | ~48-58 | ~17-21 |
| 5 | Grabación y descriptores (R1-R5) | ~40-50 | ~20-25 |
| 6 | GPU (G1-G5) | **~37-45** | **~22-27** |
| 7 | Estabilidad (S1-S7) | igual | 0 caídas en 10 pasadas |

**Por carril (objetivo tras todo):**
- grabación: 57 → ~15-25 ms por hilo;
- preparación: 38,8 → ~5-10 ms;
- espera del relay: 34 → ~0 ms en el camino crítico;
- GPU ocupada: 68 → ~30-40 ms;
- GPU parada: ~20 → ~2-5 ms;
- paso de texturas: 7,4 → ~2 ms;
- marcas de T2: +12 → ~3 ms.

**Referencias:**
- XM, con todo esto y hardware AMD: ~44 fps (RX 9070 XT y 5950X, Series X, 1080p, sin trazado de rayos).
- NV, con buena parte de las fases 1-2: 26-30 fps en general (RTX 5070 y 9800X3D, Series X, 1440p).

Con una 4060, un 5800X y el perfil Series S, lo realista son **unos 22-27 fps reales**, y 30 en el caso optimista. Con la generación de frames x2, si queda estable: ~45-55 en pantalla.

**Lo que podría empeorarlo:**
- que M2 no resuelva los alias;
- que R4 no quepa en el límite de 1 M;
- que la CPU del propio juego pese más de lo supuesto (8 núcleos son ~264 ms de núcleo por frame a 33 ms).

Tras D2 y D3, recalcula esta tabla con datos reales y enséñasela al usuario.

---

## 15. Registro de resultados (rellenar)

| Fecha | Tarea | Commit | Config | Mediana (ms) | p90 | GPU % | Prep. | Grabación/hilo | Rehechas/min | VRAM usada | Caídas/pasadas | ¿Por defecto? |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 30/11 | base | — | `texlate` | 87,9 | 103,9 | 77 | 38,8 | ~57 | 752* | ~6,3 GB | — | sí |

\* Medido con `UNSLOT`.

---

## 16. Orden de trabajo resumido (checklist)

- [ ] Preparar el ahorro de tokens (0.1): «Estado del plan» en `CLAUDE.md`, historial movido a `docs/historial.md` (con permiso), y scripts `resumen-pasada`, `medir` y `comparar`
- [ ] D1 Mapa del linaje
- [ ] D8 Línea base de estabilidad con DRED
- [ ] D2 Ruta crítica (`VICTORY_TIMELINE`)
- [ ] D3 Coste de GPU por pipeline
- [ ] D4 Censo de VRAM completo
- [ ] D5 Identidad y alias del #367
- [ ] D6 Histograma de funciones escritoras
- [ ] D7 Métricas de texturas
- [ ] **Recalcular prioridades con D2-D7 y enseñárselas al usuario**
- [ ] C1-C10 ajustes, uno a uno
- [ ] P1-P14 ports, uno a uno
- [ ] T1, T2, T3, T4, T5, T6, T7, T8 (T9 opcional)
- [ ] S1 (antes de las fases estructurales)
- [ ] M1, M3, M2, M4, M5, M6
- [ ] S3, R1, R2, R3, R5
- [ ] R4 (prototipo con una familia de shaders, luego extender)
- [ ] G1-G5
- [ ] S2, S4-S7 y 10 pasadas finales de estabilidad
- [ ] Actualizar `CLAUDE.md` con la configuración final y las cifras
