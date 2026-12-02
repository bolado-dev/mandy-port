# Estado de las tareas del plan

Registro compartido de las tareas de [optimization-plan.md](optimization-plan.md). Lo mantiene quien trabaja: personas y agentes de IA. **Es obligatorio** (apartado 0 del plan).

## Reglas

1. **Antes de empezar una tarea**, apúntala aquí y súbelo en un commit propio, antes de cualquier código:
   - estado `en curso`;
   - tu nombre o alias (un agente pone el de la persona a la que sirve, por ejemplo `alias (agente)`);
   - fecha;
   - rama.

   Si la tarea ya está `en curso` por otra persona, elige otra o coordínate en su issue o PR.
2. **Al terminar o al parar**, actualiza la fila: estado, resultado medido (mediana, p90, GPU %, caídas, con la configuración y el commit) y siguiente paso. Las cifras van también a la tabla del apartado 15 del plan.
3. Una tarea `en curso` sin cambios en **7 días** se considera libre. Quien la retome deja una nota en la columna «Notas».
4. **Estados:**
   - `pendiente`;
   - `en curso`;
   - `hecho` (medido y, si gana, encendido por defecto);
   - `descartado` (medido sin ganancia: dejar la cifra para que nadie lo repita);
   - `bloqueado` (decir por qué).
5. Una fila por tarea. Si una tarea se parte, añade subfilas (`T1a`, `T1b`…). No borres filas: un `descartado` también es información.

## Tareas

| ID | Tarea | Estado | Responsable | Rama / commit | Resultado | Fecha | Notas |
|---|---|---|---|---|---|---|---|
| 0.1 | Ahorro de tokens: scripts de resumen, `medir` y `comparar` | pendiente | | | | | |
| — | Escena fija (partida guardada, últimos 90 s en la celda) | en curso | bolado-dev | local (guion de medida, fuera del repo) | falta validar con 2 pasadas iguales | 2026-12-01 | el guion aún no está en el repo |
| D1 | Mapa del linaje del fork | en curso | bolado-dev (agente) | local/fx-bc | | 2026-12-02 | |
| D2 | Ruta crítica de un frame (`VICTORY_TIMELINE`) | pendiente | | | | | |
| D3 | Coste de GPU por pipeline o shader | pendiente | | | | | |
| D4 | Contabilidad de la VRAM | pendiente | | | | | |
| D5 | Identidad y alias del pool #367 | pendiente | | | | | incluye por qué `zc-pool` (30/11) no entró en copia cero |
| D6 | Funciones del juego que escriben memoria de GPU | pendiente | | | | | |
| D7 | Métricas de texturas | pendiente | | | | | |
| D8 | Línea base de estabilidad con DRED | pendiente | | | | | |
| C1 | Prioridad de residencia (`RESIDENCY_PRIORITY`) | pendiente | | | | | |
| C2 | Apagar `WATER_LIGHT` | pendiente | | | | | |
| C3 | Apagar `CARD_AWAKE` | pendiente | | | | | |
| C4 | Trazado de rayos encendido frente a apagado | pendiente | | | | | |
| C5 | No recortar el sitio de texturas por la generación de frames | pendiente | | | | | |
| C6 | Sesgo de mips con DLSS | pendiente | | | | | |
| C7 | Niveles bajo demanda encendidos frente a apagados | pendiente | | | | | |
| C8 | Reserva para render targets | pendiente | | | | | |
| C9 | Caché de shaders del driver (ajuste del usuario) | pendiente | | | | | |
| C10 | `RESERVE_QUIET` por defecto | pendiente | | 44e5443 | −9 ms de preparación; frame sin cambio (30/11) | 2026-11-30 | medido una vez; falta repetir con escena fija |
| P1 | `LAZY_COMPARE_MB` y `LAZY_NARROW` | pendiente | | | | | |
| P2 | `QUIET_WAITS`, `UAV_FOLD`, `WAIT_SHARE` | pendiente | | | | | |
| P3 | `PLACED_FILLS` | pendiente | | | | | |
| P4 | `CARD_ALL` | pendiente | | | | | |
| P5 | Tamaño de heap para NVIDIA y hueco nulo | pendiente | | | | | `HEAP_WINDOW` (30/11) no lo resolvió: 10.349 tablas siguen fuera |
| P6 | `TABLE_SAME` y deduplicación por lista | pendiente | | | | | `TABLE_CACHE` entre frames (30/11): más lento (117 ms) y niebla en la imagen |
| P7 | `PORT_CBV` (constantes como bytes) | pendiente | | | | | `CBV_RAW` propio (30/11): 590 ms, descartado; probar el diseño de NV |
| P8 | `INDIRECT_MERGE` | pendiente | | | | | la fusión de ExecuteIndirect del 30/11 dio 0 unibles |
| P9 | `PRESENT_QUEUE` | descartado | bolado-dev | | `PRESENT_QUEUED`: Present 51→0 ms, mediana igual (95,8 ms con DLSS); sin DLSS, pérdida de dispositivo | 2026-11-30 | revisar solo si D2 lo pide |
| P10 | `HELPER_PRIORITY` y `PASSES_HOT` | pendiente | | | | | |
| P11 | Prioridad del hilo de streaming | pendiente | | | | | |
| P12 | Bloqueo de páginas de DirectStorage | pendiente | | | | | |
| P13 | `VIEW_GUARD` | pendiente | | | | | |
| P14 | `WINDOWS_SPARSE` / `_DIRECT` | pendiente | | | | | |
| T1 | Marcar texturas leídas por tablas | pendiente | | | | | |
| T2 | Abaratar las marcas de uso en la GPU | pendiente | | | | | |
| T3 | Respaldo de mip (nunca negro) | pendiente | | | | | |
| T4 | Seguir la residencia del juego | pendiente | | | | | |
| T5 | Destilado fuera del hilo de envío y por tiles | pendiente | | | | | |
| T6 | Presupuesto de subida adaptativo | pendiente | | | | | `TEXTURE_QUEUE_FAST` (30/11): cola 1.670-2.700, sin mejora |
| T7 | Sin subidas especulativas sin sitio | pendiente | | | | | |
| T8 | Contabilidad y tope de VRAM | pendiente | | | | | |
| T9 | Sampler feedback (opcional) | pendiente | | | | | |
| M1 | Ubicación por atributos | pendiente | | | | | |
| M2 | Alias del #367 | pendiente | | | | | depende de D5 |
| M3 | El relay sin leer GPU_UPLOAD | pendiente | | | | | |
| M4 | Cursor del anillo del heap de 32 bits | pendiente | | | | | |
| M5 | Ganchos en escritores calientes | pendiente | | | | | depende de D6 |
| M6 | Reserva #1 | pendiente | | | | | ver C10 |
| R1 | Listas finas | bloqueado | | 466e64ff | THIN (30/11): llamadas del juego 0,05 µs, pero pérdida de dispositivo en 2 de 2 | 2026-11-30 | necesita S3 |
| R2 | Hilo de envío propio | pendiente | | | | | |
| R3 | Recortes de ExecuteIndirect agrupados | pendiente | | | | | |
| R4 | Descriptores leídos en el shader | pendiente | | | | | `TABLE_DIRECT` (30/11): solo 1.066 de 21.251 tablas directas, más lento |
| R5 | Menos envíos y dos frames en vuelo | pendiente | | | | | |
| G1 | Top 20 de pipelines | pendiente | | | | | depende de D3 |
| G2 | Quitar pases propios de la capa | pendiente | | | | | |
| G3 | Lecturas por PCIe | pendiente | | | | | |
| G4 | Shaders reescritos a mano | pendiente | | | | | |
| G5 | Escala de DLSS | pendiente | | | | | DLSS a 0,5: 93,3 ms, GPU 68 %, frame sin cambio (30/11) |
| S1 | Pérdida de dispositivo sin `SUBMIT_STATS` | pendiente | | | | | |
| S2 | Pérdida de dispositivo con generación de frames | pendiente | | | | | |
| S3 | THIN se cae | pendiente | | | | | |
| S4 | Cuelgues con copia cero | pendiente | | | | | depende de M2 y M3 |
| S5 | Regresión de `TILES_OUTLIVE` | pendiente | | | | | |
| S6 | Índices fuera del heap en NVIDIA | pendiente | | | | | ver P5 |
| S7 | Protección contra TDR | pendiente | | | | | |
