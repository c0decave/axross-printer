[English](README.md) | [Deutsch](README_de.md) | [Polski](README_pl.md) | **Español**

# axross-printer

Imprime **directamente en la impresora**: IPP/IPPS (AirPrint, IPP Everywhere), puerto raw 9100 con PJL, LPD y USB. Sin CUPS, sin el spooler de Windows. Linux, macOS y Windows, como línea de comandos y como ventana egui que comparten un único motor.

**Estado: 0.1.0, la primera versión. Aún sin probar en impresoras reales.** Las pruebas automáticas pasan en la CI en Linux, Windows y macOS, con impresoras falsas en loopback y archivos de referencia escritos por CUPS; **no se ha usado ninguna impresora real** (red, raw 9100, USB), y en Windows y macOS no se han probado los programas a mano (véase [qué está verificado](docs/README-full_es.md#qué-está-verificado)).

![La lista de impresoras, el estado, los consumibles y la cola (en español)](docs/screenshots/main-dark-es.png)

| Ajustes (en español) | Diálogo de impresión con vista previa | Pregunta sobre el certificado |
|---|---|---|
| ![Ajustes](docs/screenshots/settings-dark-es.png) | ![Imprimir](docs/screenshots/print-dark.png) | ![Confianza](docs/screenshots/trust-dark.png) |

(Las demás imágenes muestran la interfaz en inglés: [añadir impresora](docs/screenshots/add-dark.png), [explorador de archivos](docs/screenshots/files-dark.png), [cola](docs/screenshots/batch-dark.png). El modo oscuro es el predeterminado; también hay uno claro.)

## Por qué

1. **Directo**: habla IPP, raw 9100, LPD y USB por sí mismo; nada que instalar ni configurar en el sistema operativo.
2. **El PDF pasa tal cual** cuando la impresora acepta PDF, así conservas la calidad propia de la impresora.
3. **Renderizadores y codificadores propios** (PWG Raster y Apple URF, idénticos byte a byte a CUPS; PCLm, PCL XL, PCL 5 y PostScript son **experimentales**: comprobados con decodificadores independientes, aún no en impresoras reales) cuando no la acepta: Rust puro, sin Ghostscript, sin GPL.
4. **Nunca adivina el lenguaje de una impresora**: las impresoras raw, LPD y USB reciben un perfil, hallado por PJL, SNMP o el ID de dispositivo USB, o fijado por ti.
5. **IPPS por defecto, con fijación de certificados** (confianza en el primer uso): ves la huella, un certificado cambiado es un error duro. El `ipp://` sin cifrar solo por impresora y con una advertencia.
6. **Un estado que se puede leer**: estado, motivos, consumibles, contador de páginas, cola de trabajos, cancelar, identificar (IPP, SNMP Printer-MIB, PJL).
7. **Descubrimiento**: mDNS/DNS-SD, una exploración de subred opcional, impresoras USB.
8. **Cuidadoso por construcción**: PJL es un constructor tipado (sin comandos de sistema de archivos ni de ajustes); los archivos PS/PCL ya preparados (y los PDF enviados tal cual) se analizan, y el análisis es una barrera heurística, no un entorno aislado: las operaciones de control de la impresora con nombre (sistema de archivos PJL, `setsystemparams`, el disco de la impresora) y el PostScript que construye código mientras se ejecuta son un **aviso** con los motivos, y el archivo se envía: por defecto no se bloquea nada. El aviso se puede desactivar en los ajustes (entonces no se analiza nada), y un modo estricto opcional (`--strict-scan`, un ajuste) restablece los rechazos ([docs/SCANNER.md](docs/SCANNER.md)).
9. **Nunca se congela**: cada socket, cada manejador USB y cada renderizado se ejecuta en un trabajador con presupuesto de tiempo y cancelación; probado con impresoras que aceptan y luego se quedan paradas.
10. **Envíalo tal cual cuando quieras**: `--as-is` (o la casilla, o un ajuste) envía los bytes del archivo sin cambios, sin renderizar, sin convertir, sin envoltura; las opciones que necesitan renderizar se ignoran con un aviso.
11. **Un explorador de archivos pensado para imprimir**: lugares, marcadores, búsqueda en subcarpetas (nunca bloquea, se puede detener), copiar/mover/renombrar/eliminar, una vista previa de la primera página; suelta archivos sobre una impresora, o selecciona muchos e imprímelos como lote: un trabajo por archivo en una cola en la que un fallo nunca detiene a los demás.
12. **Busca un protocolo mejor, nunca cambia a tus espaldas**: tras una conexión correcta el programa comprueba (en segundo plano, con límites, como mucho una vez al día) si la *misma* impresora, demostrado por UUID, número de serie o MAC y nunca solo por la dirección, también habla IPPS u otro protocolo mejor, y lo sugiere: una línea `info:`, un aviso en la ventana con Cambiar / Ahora no / Nunca. La dirección antigua se conserva como respaldo; un certificado nuevo sigue pasando por la pregunta de confianza; el `ipp://` sin cifrar solo se menciona.
13. **Sin telemetría, sin servidor**: nada espera conexiones; solo mientras busca impresoras escucha sus respuestas mDNS (UDP 5353, red local; puede que el cortafuegos te pregunte). El único tráfico va a impresoras que nombras o encuentras en la red local - y, solo si lo activas o lo pides, una petición al día a GitHub por versiones nuevas (firmadas; desactivado por defecto).
14. **Cuatro idiomas**: alemán, inglés, polaco y español, en la ventana, en la línea de comandos (incluido `--help`) y en la documentación. Decide el idioma del sistema (alemán si no es ninguno de los cuatro); Lo anulan, por este orden, `--lang xx`, `AXROSS_LANG` y los ajustes, y los ajustes cambian al instante.

### Enviar un archivo `.ps`, `.pcl` o `.prn` ya preparado

El analizador es honesto sobre lo que puede hacer: PostScript es un lenguaje de programación, así que no puede demostrar que un archivo sea inofensivo. Lo que hace **de forma fiable**: encuentra en el texto operaciones de dispositivo con nombre y PJL fuera de una lista de permitidos. Lo que **no** puede: ver a través de un programa que calcula lo que ejecuta. Un archivo así recibe un aviso claro con los motivos y se envía (el comportamiento por defecto; el modo estricto, opcional, lo rechaza, y entonces decides archivo por archivo). Muchos controladores escriben archivos así, por lo que no es prueba de un ataque; enviar uno sigue significando que la impresora ejecuta el código del archivo. Imprimir un PDF o una imagen nunca tiene este problema. Detalles, qué está verificado y los límites: [docs/SCANNER.md](docs/SCANNER.md).

## Inicio rápido

Desde el código fuente (Rust 1.95 o posterior):

```sh
cargo build --release                         # target/release/axross-printer y axross-printer-gui

axross-printer discover                       # impresoras de esta red (mDNS); --usb, --subnet 192.168.1.0/24
axross-printer add office ipps://printer.local/ipp/print      # te pide que confirmes el certificado
axross-printer add labels socket://10.0.0.7 --language pclxl  # raw 9100: di qué habla (o deja que `add` pregunte a la impresora)
axross-printer status -P office               # estado, consumibles, contador de páginas
axross-printer print report.pdf -P office -n 2 --duplex long --pages 1-3
axross-printer print photo.jpg -P office --media letter --scale fill
axross-printer print job.ps -P labels --as-is                 # los bytes del archivo, sin renderizar ni convertir
axross-printer print report.pdf -P labels --dry-run           # lo que se enviaría, no se envía nada
axross-printer print a.pdf b.ps c.png -P office               # en orden, un resultado por archivo, exit 0 = todo fue bien, 1 = uno falló
axross-printer upgrade -P labels --check      # ¿la misma impresora también habla IPPS? (--to ipps cambia, --revert vuelve)
axross-printer jobs -P office                 # la cola de la impresora;  cancel -P office 12
axross-printer gui --lang es                  # la ventana (desde un terminal pasa a segundo plano; -F la deja ahí)
```

Más: **[el README completo](docs/README-full_es.md)**, el [diseño](docs/DESIGN.md), las [notas sobre USB](docs/USB.md).

## Licencia

Apache-2.0, véase [LICENSE](LICENSE).
