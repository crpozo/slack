# Optimización: lista de tareas

Rama `perf/10x`, creada desde `main` (68cd530, lo desplegado). Empezó el 26-12-2026 a las 20:41; plazo: 3 horas (hasta las 23:41).
Si la sesión se corta, se sigue desde aquí: cada fila dice en qué está.

**Lo que nota la gente (René):** abrir la app instalada en el móvil y, a veces, cambiar de canal.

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
- `node perf/lambdas.mjs <carpeta>` empaqueta las funciones del servidor y mide su carga.
- La red es **simulada**: 250 ms por fichero sin caché, 120 ms por fichero con hash, 480 ms Google Fonts, 700 ms conectar el WebSocket, 220 ms por respuesta, 10 Mbit/s. En producción, desde el ordenador de René: `index.html` 0,84 s la primera vez (0,36 a 0,39 s los siguientes), Google Fonts 0,35 s.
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

## Lista, por lo que tarda × las veces que pasa

| #   | Qué                                                                                            | Hoy                                             | Zona | Estado    |
| --- | ---------------------------------------------------------------------------------------------- | ----------------------------------------------- | ---- | --------- |
| 1   | La app instalada no guarda nada: cada apertura espera a `index.html` y a `config.json` por red | 500 ms o más en cada apertura; sin red, no abre | A    | pendiente |
| 2   | La letra de AI News (Google Fonts) frena el primer pintado de toda la app                      | hasta 480 ms con la caché vacía                 | A    | pendiente |
| 3   | El historial de un canal solo se pide al tocarlo                                               | 482 ms por canal no visto                       | C    | pendiente |
| 4   | JavaScript de tareas, llamadas, calendario y habilidades descargado y ejecutado al abrir       | 1,19 MB, 354 KB comprimidos con el CSS          | B    | pendiente |
| 5   | zod entero en cada función del servidor (443 KB de unos 970) y en el móvil                     | 146–505 ms de carga por función en frío         | D    | pendiente |
| 6   | Pasos del servidor uno detrás de otro (conectar, mensaje, historial)                           | por medir                                       | E    | pendiente |
| 7   | Las demás pantallas: tareas, calendario, notas, noticias, ventas, Vault, música, insights      | por medir                                       | F    | pendiente |
| 8   | Repintados de más en la lista de canales y en los mensajes                                     | 558 ms de hilo ocupado al reabrir               | C    | pendiente |
| 9   | Tests lentos                                                                                   | 44 s web, 26 s servidor                         | G    | pendiente |

## Fallos que ya estaban

- `composerPaste.test.tsx` falla en un Windows en español: espera `9,000` y sale `9.000`.
