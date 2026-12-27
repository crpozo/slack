# Optimización: lista de tareas

Rama `perf/10x`, creada desde `main` (68cd530, lo desplegado). Empezó el 26-12-2026 a las 20:41; plazo: 3 horas de trabajo, que con la pausa de 21:01 a 21:52 acaban a las 00:32.
Si la sesión se corta, se sigue desde aquí: cada fila dice en qué está.

**Lo que se nota:** abrir la app instalada en el móvil y, a veces, cambiar de canal.

## Reglas (también para cada subagente)

- Nunca sin permiso: escribir o borrar en una base de datos real, subir ficheros a la nube, enviar correos o mensajes, cobrar, publicar (`push`, `deploy`) o instalar algo nuevo.
- No se usan claves de verdad. Todo se mide contra `perf/server.mjs`, con datos inventados.
- Un commit por mejora. Misma prueba tres veces antes y tres después; vale la del medio.
- El resultado tiene que ser idéntico: mismos datos, orden, permisos y textos.
- Si no mejora con claridad, se deshace y se apunta por qué.
- Una caché dice cuándo caduca y nunca se comparte entre personas.

## Cómo se mide

- `node perf/bench.mjs <dist> 3 móvil reabrir,desalojada` abre la app de verdad en Edge como un móvil (390x844, CPU 4 veces más lenta).
- `node perf/bench.mjs <dist> 5 móvil canal` toca canales y espera a ver los mensajes.
- `NET=mala` delante imita poca cobertura (900 ms por fichero sin caché, 450 ms por fichero con hash, 1 Mbit/s).
- `node perf/screens.mjs <dist> 3 "noticias otro día,tareas,tablero"` abre las demás pantallas.
- `ANTES=<carpeta anterior> node perf/lambdas.mjs <carpeta>` empaqueta las funciones del servidor y compara su carga.
- `node perf/ws-handlers.mjs --tls channel` mide una función del WebSocket con conexiones nuevas.
- La red es **simulada**: 250 ms por fichero sin caché, 120 ms por fichero con hash, 480 ms Google Fonts, 700 ms conectar el WebSocket, 220 ms por respuesta, 10 Mbit/s. En producción, medido desde un ordenador: `index.html` 0,84 s la primera vez (0,36 a 0,39 s los siguientes), Google Fonts 0,35 s.
- Sin datos reales de usuarios: la sesión de AWS (SSO) está caducada y la app no tiene analítica de tiempos.

## Medida de partida (medianas)

| Qué                                                                 | Hoy                                 |
| ------------------------------------------------------------------- | ----------------------------------- |
| Reabrir la app: primer pintado / canales / datos al día             | 804 / 1239 / 2272 ms                |
| Igual, si el móvil vació su caché: primer pintado / canales / datos | 1780 / 1934 / 2847 ms               |
| Descarga con la caché vacía                                         | 393 KB, 14 peticiones               |
| Abrir la app sin conexión                                           | no abre                             |
| Tocar un canal no visto en esta sesión: ver mensajes                | 482 ms                              |
| Tocar un canal ya visto                                             | 121 ms                              |
| Funciones del servidor: peso / carga en este ordenador              | casi todas 0,95–2,1 MB / 146–505 ms |
| Tests: web / servidor                                               | 44 s / 26 s                         |

## Resultado (ordenador en calma, versiones alternadas, medianas)

| Qué                                                         | Antes                    | Después          | ¿Lo nota una persona?         |
| ----------------------------------------------------------- | ------------------------ | ---------------- | ----------------------------- |
| Mala cobertura, caché vaciada: primer pintado / canales     | 4060 / 4164 ms           | 380 / 836 ms     | Sí                            |
| Mala cobertura, reabrir: primer pintado / canales           | 1972 / 2400 ms           | 436 / 935 ms     | Sí                            |
| 4G, caché vaciada: primer pintado / canales                 | 1744 / 1859 ms           | 436 / 999 ms     | Sí                            |
| 4G, reabrir: primer pintado / canales                       | 796 / 1228 ms            | 376 / 881 ms     | Sí                            |
| Ordenador, reabrir: primer pintado / canales                | 672 / 737 ms             | 212 / 301 ms     | Sí                            |
| Primera apertura de todas, 4G / mala cobertura: canales     | 3193 / 7010 ms           | 2406 / 6312 ms   | A veces                       |
| Abrir sin conexión                                          | no abre                  | abre             | Sí                            |
| Canal nuevo ya cargado por adelantado                       | unos 450 ms              | unos 100 ms      | Sí                            |
| Canal nuevo que no dio tiempo a adelantar                   | unos 450 ms              | unos 400 ms      | No                            |
| Canal ya visto                                              | 114 ms                   | 119 ms           | No                            |
| AI News otro día                                            | 4626 ms                  | 637 ms           | Sí                            |
| Tareas / tablero, primera vez                               | 1012 / 924 ms            | 649 / 662 ms     | A veces                       |
| Carga de una función del servidor (`authorizer`, `connect`) | 147 / 146 ms             | 58 / 61 ms       | A veces, tras un rato sin uso |
| Lista de canales con conexiones nuevas a la base de datos   | 172 ms de CPU, 51 conex. | 119 ms, 9 conex. | A veces, tras un rato sin uso |
| Tests de infraestructura                                    | 186 s                    | 49 s             | No (acorta los despliegues)   |

## Lista

| #   | Qué                                                                | Zona | Estado                                                                                                                            |
| --- | ------------------------------------------------------------------ | ---- | --------------------------------------------------------------------------------------------------------------------------------- |
| 1   | La app instalada no guardaba nada: cada apertura esperaba a la red | A    | Hecho                                                                                                                             |
| 2   | La letra de AI News frenaba el primer pintado                      | A    | Hecho                                                                                                                             |
| 3   | El historial de un canal solo se pedía al tocarlo                  | C    | Hecho: hasta 8 por conexión, de uno en uno                                                                                        |
| 4   | JavaScript que no hace falta al abrir                              | B    | Descartado: 567 → 208 KB en el trozo inicial, pero ni un milisegundo claro y 9 peticiones más. Queda en la rama `perf/zona-b`     |
| 5   | zod entero en cada función y en el móvil                           | D    | Hecho                                                                                                                             |
| 6   | Pasos del servidor uno detrás de otro                              | E    | Casi todo descartado: ahorra de 6 a 12 ms, no lo nota nadie. Hecho: 8 conexiones a DynamoDB en vez de 50                          |
| 7   | Las demás pantallas                                                | F    | Hecho AI News y Tareas. Descartado Ventas en el servidor: 60 líneas reescritas para ahorrar milisegundos                          |
| 8   | Repintados de más                                                  | C    | Hecho: en táctil, la barra de un mensaje se construye al pulsarlo (canal ya visto con lo demás puesto: 164 → 111 ms, 24 muestras) |
| 9   | Tests lentos                                                       | G    | Hecho en infraestructura. Compartir procesos en web y servidor rompe tests: descartado                                            |

## Qué se guarda y cuándo caduca

- **La app en el dispositivo** (`sw.js`): página, ajustes públicos y ficheros con hash. Igual para todos, nada de personas. Se comprueba en cada apertura; tras 7 días sin comprobarse, la app espera hasta 4 s a la versión nueva. Se apaga con `SAVE_APP = false`.
- **Historiales adelantados**: en la foto local de cada persona, que ya existía; se releen al abrir el canal y se borran al cerrar sesión.
- **AI News**: la copia que ya tenía el navegador, igual para todo el equipo; sin noticias de más de 48 h y siempre sustituida por la lista nueva.
- **Tareas**: solo el identificador del primer tablero; se borra al cerrar sesión.

## Al publicar

Fusionar en `main` despliega a producción. Tras cada despliegue, la primera apertura puede enseñar la versión anterior y el aviso «New version available».

## Descartado por coste (27-12-2026)

La app la usan 2 personas: no compensa pagar más. Si algún día la usa mucha más gente, por este orden:

- Más memoria para las funciones de apertura (512 → 1769 MB): unas 3,5 veces más CPU.
- Mantener calientes las funciones de apertura.
- Leer las noticias en segundo plano, y un índice para el catálogo de habilidades.

## Riesgo por mirar pronto

- `channel.list` pesa 127,8 KB con 60 canales y 25 personas inventadas; el máximo de API Gateway es 128 KB. Si se pasa, la app no recibe sus canales. Hay que medir el tamaño real.

## Fallos que ya estaban, cada uno en su commit

- Abrir sin conexión con la sesión caducada llevaba al login.
- Si alguien escribía mientras otra persona se conectaba, esa conexión podía quedarse sin mensajes en vivo.
- Al cerrar sesión, la lista del Vault (nunca las contraseñas) y el informe de Insights seguían en memoria para la siguiente persona de esa pestaña.
- `composerPaste.test.tsx` fallaba en un Windows en español, y el test de CORS de `prod.test.ts` se quedaba sin tiempo.
