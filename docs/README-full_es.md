[English](README-full.md) | [Deutsch](README-full_de.md) | [Polski](README-full_pl.md) | **Español**

# axross-printer: el README completo

[README corto](../README_es.md) · [Diseño](DESIGN.md) · [USB](USB.md) · [Registro de cambios](../CHANGELOG.md)

## Qué es

- Una herramienta que envía los trabajos de impresión **directamente** a una impresora: IPP/IPPS, raw 9100 (AppSocket) con PJL, LPD (RFC 1179), USB.
- Un motor, dos interfaces: `axross-printer` (línea de comandos) y `axross-printer-gui` (egui). Cada acción de la ventana tiene su equivalente en la línea de comandos.
- Rust puro, sin sistema de impresión, sin entorno async, sin biblioteca en C. Apache-2.0.
- Solo imprimir y estado de solo lectura. Sin escaneo, sin fax, sin configuración de la impresora, sin firmware.
- Cuatro idiomas (alemán, inglés, polaco, español): ventana, línea de comandos con `--help`, documentación. El idioma sale de `--lang xx`, del ajuste (ventana: Ajustes, `language` en `settings.toml`), de `AXROSS_LANG` y del idioma del sistema; si no es ninguno de los cuatro, se usa alemán. Los archivos de registro siguen en inglés. Lo que informa la impresora o la red (valores IPP, PJL, textos de error del sistema, nombres de archivo) se muestra tal cual; los motivos de estado reciben una descripción junto a la palabra clave.

## Plataformas

| | Linux | macOS | Windows |
|---|---|---|---|
| IPP/IPPS, raw 9100, LPD, mDNS, SNMP | construido y probado | construido en CI, no ejecutado a mano | construido en CI, no ejecutado a mano |
| USB | `/dev/usb/lp*` o nusb | nusb (sin verificar) | `usbprint` (sin verificar, no compilado aquí) |
| Ventana | X11 y Wayland | sí | sí |

## Instalación

- `cargo build --release` da `target/release/axross-printer` y `axross-printer-gui`.
- `axross-printer-gui --install-desktop-entry` añade la entrada del menú de aplicaciones (icono, id `io.github.c0decave.axross-printer`, nombres y descripción en cuatro idiomas); `--remove-desktop-entry` quita exactamente lo que escribió.
- Archivos de versión (tras la primera versión): los programas sueltos para Linux, macOS y Windows, archivos con ambos, un AppImage y un DMG de la ventana; véase [RELEASING.md](RELEASING.md). Los paquetes de distribución se construyen con `--no-default-features --features system-certs` (sin comprobación de actualizaciones; actualiza el gestor de paquetes).
- Los programas de macOS y la app no están firmados por Apple ni notarizados: Gatekeeper te pide que los permitas una vez (Ajustes del Sistema › Privacidad y seguridad › Abrir igualmente). La firma que comprueban las actualizaciones es la del propio mantenedor y no depende de ello.
- **Salir**: el botón «Salir», Ctrl+Q (Cmd+Q en macOS) y el botón de cerrar de la ventana hacen lo mismo; mientras haya trabajos de impresión en curso o en espera, la ventana pregunta antes: seguir esperando, cancelar los trabajos y salir, o salir de todos modos. Un trabajo en cola nunca se pierde sin esa pregunta. Un SIGTERM/SIGINT, «Salir» del Dock de macOS o «salir de todos modos» cierran el programa sin ella, pero entonces los trabajos sin terminar se nombran en el registro (warn) y el siguiente inicio dice cuáles se interrumpieron (y los muestra en el historial).
- **Actualizaciones**: desactivadas por defecto: no se pregunta nada a GitHub. Acerca de › Actualizaciones: «Avisar cuando haya una» (una petición al día) o «Descargar e instalar por sí mismas» (nunca un reinicio); «Buscar actualizaciones…» pregunta una vez. `axross-printer update [--check]` hace lo mismo en la línea de comandos, solo cuando lo ejecutas. Una versión solo se acepta si su `SHA256SUMS` lleva una firma válida de la clave de versiones integrada en el programa y coinciden el SHA-256 del archivo y una ejecución del programa nuevo (`--self-test`); el programa antiguo queda como `<nombre>.previous`. `AXROSS_PRINTER_NO_UPDATE_CHECK=1` mantiene desactivadas las comprobaciones en segundo plano.

## Impresoras

- Formas de dirección: `ipps://host[:631]/ipp/print`, `ipp://...` (permiso por impresora), `socket://host[:9100]`, `lpd://host/cola`, `usb://Fabricante/Modelo?serial=...`.
- `-P` acepta un nombre guardado o una dirección.
- Impresoras guardadas: `printers.toml` en `~/.config/axross-printer` (`%APPDATA%` en Windows, `~/Library/Application Support` en macOS), sin secretos.
- El **perfil** de una impresora (raw, LPD, USB): `language` (`pclxl`, `pcl`, `ps`, `pdf`, `pwg`, `urf`), `dpi`, `color`, `duplex`, `paper`, `pjl`, `snmp`.
- `add` sin `--language` pregunta a la impresora (PJL `INFO CONFIG`, tabla de intérpretes SNMP, ID de dispositivo USB), dice de dónde vino la respuesta y prefiere PCL XL, luego PostScript, luego PCL 5. Si la impresora no dice nada, se detiene: **el programa nunca adivina**.
- `known_printers.toml` contiene los certificados fijados (SHA-256 del certificado hoja, por `host:port`).

## Comandos

- `discover [--timeout S] [--subnet CIDR] [--usb] [--json]`: mDNS (`_ipps._tcp`, `_ipp._tcp`, `_pdl-datastream._tcp`, `_printer._tcp`), la exploración opcional de 631/9100/515 en una red privada de /22 a /30, USB.
- `add NOMBRE DIRECCIÓN [--language L] [--queue Q] [--dpi N] [--paper P] [--mono] [--duplex] [--pjl|--no-pjl] [--allow-plain-ipp] [--no-snmp] [--no-check]`, `add NOMBRE --usb [N]`, `remove`, `printers`.
- `info -P P`: modelo, formatos, resoluciones, soportes, caras, qué habla la impresora y cómo se sabe; `status -P P`: estado, motivos, mensaje, consumibles, contador de páginas.
- `print ARCHIVO... -P P` con `-n/--copies`, `--duplex long|short|off`, `--media`, `--color|--gray|--mono`, `--quality`, `--pages 1-3,7`, `--orientation`, `--scale fit|fill|none`, `--dpi`, `--format`, `--title`, `--hide-name`, `--wait`, `--as-is` / `--raw-file`, `--pjl-wrap`, `--render`, `--no-scan-warnings`, `--strict-scan`.
- `print --dry-run` muestra el plan (y la respuesta Validate-Job de la impresora); `--save ARCHIVO` escribe los datos convertidos; `--offline LANG --save ARCHIVO` convierte sin impresora.
- `jobs -P P [--all]`, `cancel -P P ID`, `identify -P P`, `trust -P P [--remove]`, `history [--clear]`, `gui`.
- Opciones de conexión: `--timeout`, `--trust-fingerprint SHA256:..`, `--replace-pin`, `--insecure-tls`, `--allow-plain-ipp`, `--user` con `--password-file`/`--password-stdin`/`AXROSS_PRINTER_PASSWORD`, `--community`, `--json`, `--debug`; además `--lang xx`.
- Códigos de salida: 0 correcto, 1 error local, 2 uso, 3 impresora inalcanzable, 4 impresora rechazó, 5 confianza del certificado, 6 falló o se rechazó la conversión.
- La ventana iniciada desde un terminal pasa a segundo plano (`-F`, `--foreground` o `--debug` la dejan ahí).
- Al confirmar un certificado en la línea de comandos vale «yes» y la palabra del idioma («ja», «tak», «sí»).

## Un protocolo mejor de la misma impresora

Tras cada conexión correcta (`add`, `print`, `status`, `info`, la actualización de la ventana) el programa comprueba, en un trabajador y en pocos segundos, si **el mismo dispositivo** también habla algo mejor, y lo **sugiere**. Nunca retrasa ni bloquea un trabajo: la línea de comandos pregunta después de mostrar el resultado del trabajo, la ventana pregunta en un trabajador.

- **Qué se pregunta**: IPPS (631, luego 443 con `/ipp/print`; solo Get-Printer-Attributes, con el certificado fijado), IPP sin cifrar (631, solo lectura), raw 9100 (una simple conexión; PJL `INFO ID` solo cuando el perfil de la impresora dice que habla PJL), LPD 515 (una simple conexión, sin trabajo), los registros DNS-SD que el descubrimiento ya encontró, SNMP (número de serie y MAC de la Printer-MIB) cuando la impresora tiene SNMP activado. A un punto final consultado nunca se envía ninguna credencial.
- **El mismo dispositivo, demostrado**: por `printer-uuid` (IPP), el UUID de DNS-SD, el número de serie (ID de dispositivo IPP, PJL, SNMP, ID de dispositivo USB) o la MAC. Ambas partes deben tener un identificador del mismo tipo y debe coincidir; uno que no coincide (otro UUID en el otro puerto) descarta el punto final. La dirección sola nunca es una prueba. Una impresora USB que también está en la red se muestra cuando su número de serie coincide con el de una impresora de red; a USB nunca se le empuja a cambiar.
- **Prioridad**: IPPS (cifrado, estado completo, negociación de formatos, consumibles) sobre IPP sobre 9100 con PJL sobre LPD. El `ipp://` sin cifrar necesita permiso por impresora, así que solo se sugiere a una impresora que ya usa algo peor **y** se guardó con `--allow-plain-ipp`; en otro caso se menciona como «disponible, sin cifrar».
- **Una sugerencia**: línea `info:` de la línea de comandos por stderr; `axross-printer upgrade -P NOMBRE [--to ipps|ipp|raw] [--check] [--revert] [--never] [--probe|--no-probe]`; en la ventana un aviso en la impresora con **Cambiar**, **Ahora no** (una semana) y **Nunca para esta impresora**, y **Volver atrás** después de un cambio. Un cambio conserva el perfil antiguo como `fallback` de la impresora (un nivel), vuelve a comprobar la identidad por el nuevo punto final y solo después fija su certificado. Un certificado visto por primera vez pasa por la pregunta de confianza habitual.
- **Ajuste**: `auto_upgrade_ipps` en `settings.toml` (ventana Ajustes: «Cambiar automáticamente a IPPS cuando la misma impresora lo ofrezca»), **desactivado por defecto**. Activado: un punto final IPPS demostrado y con certificado fijado se toma enseguida; un certificado nuevo lo sigues confirmando tú, el IPP sin cifrar nunca se elige así.
- **En caché y acotado**: la respuesta se guarda en `alternatives.toml` y vale un día; se vuelve a preguntar cuando cambió la dirección o tras una conexión fallida. Cada punto final tiene límites de tiempo cortos y toda la comprobación cinco segundos. `no_probe` («buscar protocolos mejores» desactivado, `add --no-probe`, `upgrade --no-probe`) y «Nunca» no envían ningún tráfico de comprobación; `--no-upgrade-check` lo omite para una ejecución.
- No es automático: volver al respaldo tras un trabajo fallido (`upgrade --revert` / «Volver atrás» lo hacen a petición).

## Explorador de archivos, arrastrar y soltar, lotes

La pestaña **Archivos** de la ventana es un pequeño gestor de archivos que sabe qué puede aceptar una impresora.

- **Navegación**: Atrás, Adelante, Subir, Inicio, Recargar; una barra de ruta editable (`~` es tu carpeta personal); lugares (Inicio, Escritorio, Documentos, Descargas, volúmenes montados), marcadores que añades con «Marcar carpeta», carpetas recientes. Los marcadores, la última carpeta, el filtro (solo imprimibles o todos los archivos), los archivos ocultos y el orden se guardan en `ui.toml` de la carpeta de configuración (escrito bajo el bloqueo del almacén, en un archivo temporal que se renombra).
- **Lista**: nombre, tamaño, tipo, modificado (UTC); un clic en la cabecera ordena (las carpetas quedan primero). Por defecto solo se lista lo que se puede imprimir (PDF, PostScript, PCL / PCL XL, PNG, JPEG, TIFF, PWG, URF, texto); «Todos los archivos» muestra el resto.
- **Filtro y búsqueda**: escribir filtra la carpeta al instante (sin distinguir mayúsculas; un texto con `*` o `?` es un glob que debe coincidir con todo el nombre, si no una subcadena). Intro, o «Buscar en subcarpetas», busca por debajo de la carpeta actual en un trabajador: los resultados aparecen mientras tanto, los más cercanos primero, hasta 12 niveles, 2000 resultados y 20000 carpetas; las carpetas ilegibles se cuentan y se omiten; los enlaces simbólicos nunca se recorren, así que un bucle no la atrapa; «Detener búsqueda» la termina y conserva lo encontrado.
- **Operaciones con archivos**: Nueva carpeta, Renombrar (F2), Copiar / Cortar / Pegar (Ctrl+C / Ctrl+X / Ctrl+V) dentro del explorador, mover arrastrando a una fila de carpeta, Eliminar, «Mostrar en el gestor de archivos». Las copias largas se ejecutan en un trabajador con barra de progreso y Cancelar; un conflicto de nombres pregunta Reemplazar / Conservar ambos / Omitir (y «para todos»), igual que un Renombrar a un nombre que ya tiene otro archivo (un renombrado nunca reemplaza por sí solo); Eliminar, copiar y mover nunca entran en un punto de montaje (otro volumen dentro de la carpeta): se niegan con un mensaje; si un archivo falla se informa y el resto sigue; un enlace se copia y se elimina como enlace, las tuberías, los dispositivos y los sockets nunca se abren; una copia se escribe con un nombre temporal y se renombra, así que una copia cancelada no deja medio archivo. **Eliminar es permanente y pregunta antes: no hay papelera** (una laguna a propósito: el crate `trash` traería un árbol de dependencias grande para la integración con el escritorio; se puede añadir después detrás de la barrera de la cadena de suministro).
- **Vista previa** del archivo seleccionado, solo cuando es barata: las primeras líneas de un archivo de texto (8 KiB leídos), la primera página de un PDF o una imagen con el mismo renderizador y presupuesto de tiempo que al imprimir (los archivos de más de 32 MiB y todo lo que no sea un archivo normal no la tienen; el tamaño se mira antes de leer, y un PDF cuyas imágenes o flujos necesitarían más que el presupuesto de memoria de la vista previa no la tiene, con el motivo). Los archivos PostScript y PCL no se renderizan.
- **Teclado**: Intro abre una carpeta o imprime los archivos seleccionados, Retroceso sube, Alt+Izquierda / Alt+Derecha atrás y adelante, flechas, Mayús+flechas, Inicio/Fin, Ctrl+A, Supr, F2, F5, Ctrl+Mayús+N, Ctrl+F (filtro), Ctrl+L (ruta), Esc y búsqueda al teclear (el primer nombre que empieza por lo que escribes). Ctrl+clic y Mayús+clic seleccionan varios archivos. (Aún no hay selección con rectángulo.)
- **Nunca se congela**: la ventana nunca toca el sistema de archivos; cada listado, búsqueda, vista previa y operación se ejecuta en un hilo de trabajo. Una carpeta que no responde (un montaje de red parado) muestra «leyendo la carpeta...» y puedes ir a otro sitio; como mucho 12 peticiones pueden esperar a la vez al sistema de archivos, luego el trabajador lo dice; una petición que no vuelve en un minuto se abandona (su sitio vuelve a estar libre). Las pruebas de presupuesto de tiempo ejecutan la ventana contra un sistema de archivos que se detiene.

**Arrastrar y soltar.** Suelta archivos desde tu gestor de archivos sobre una impresora de la lista: se abre el diálogo de impresión con esa impresora; soltados en cualquier otro sitio van a la impresora seleccionada. Los archivos seleccionados del explorador se arrastran a una impresora del mismo modo. Una carpeta soltada pregunta primero: dice cuántos archivos imprimibles contiene (sin mirar las subcarpetas salvo que marques la casilla) e imprime los que confirmes.

**Imprimir varios archivos.** Seleccionar varios archivos y pulsar Imprimir, o soltar varios, abre el diálogo de impresión como lote: las opciones valen para cada archivo, el plan y la vista previa muestran el primero. Pulsa Imprimir y abajo aparece la **cola**: un trabajo por archivo con su propio estado (esperando, analizando, enviando, hecho, fallido, cancelado), una barra de progreso, si salió «tal cual» o «renderizado», y Cancelar; «Cancelar todos» y «Quitar terminados». Un archivo que falla nunca detiene a los demás. Los archivos van uno tras otro por defecto; «todos a la vez» es para impresoras IPP (raw 9100, LPD y USB aceptan un trabajo cada vez, se pida lo que se pida) y envía como mucho `parallel_jobs` archivos juntos (ventana Ajustes, `settings.toml`, por defecto 3, como mucho 8). Un aviso del análisis (véase SCANNER.md) se muestra en la fila del propio archivo con un enlace «detalles» y nunca detiene el lote. En modo estricto, un archivo con código que no se puede comprobar pregunta, con «enviar este y todos los archivos restantes del lote igualmente»; las operaciones de control de la impresora con nombre se rechazan para cada archivo.

**Línea de comandos.** `axross-printer print a.pdf b.ps c.png -P office` imprime en orden y escribe una línea de resultado por archivo y un resumen. Por defecto un fallo no detiene a los demás (`--continue-on-error`); `--stop-on-error` se detiene tras el primer fallo. El código de salida con varios archivos es 0 (todos fueron bien), 1 (al menos uno falló) o 2 (uso); con un archivo conserva los códigos específicos de arriba.

## Cómo se decide un trabajo

**Enviar tal cual** va antes que todo lo demás cuando lo pides: `print --as-is` (alias `--raw-file`), la casilla «Enviar el archivo tal cual (sin conversión)» de la ventana o el ajuste «Enviar siempre los archivos tal cual cuando sea posible» (una impresora puede tener su propia elección; `add NOMBRE DIRECCIÓN --as-is|--render` o la casilla en la página de la impresora). Los bytes del archivo salen sin cambios: no se renderiza, convierte ni envuelve nada, sea cual sea el formato. IPP: Print-Job con el formato detectado (`application/pdf`, `application/postscript`, `application/vnd.hp-PCL`, `image/jpeg`, `image/png`, `image/pwg-raster`, `image/urf`, ... o `application/octet-stream`); un formato que la impresora no lista es un aviso y se envía igualmente. Raw 9100 y USB: solo los bytes, aunque el perfil de la impresora diga PJL; `--pjl-wrap` añade solo la envoltura (UEL, `@PJL JOB`, `EOJ`) con copias, doble cara y papel, nunca `ENTER LANGUAGE`. LPD: el archivo de datos binario (`l`) como siempre. Las opciones que necesitarían renderizar (escalado, `--dpi`, `--format`, orientación e intervalos de páginas en impresoras raw) se ignoran con un aviso; los atributos del trabajo IPP (copias, caras, soporte, color, intervalos de páginas que aplica la impresora) siguen enviándose; en raw, LPD y USB las copias, la doble cara y el papel necesitan `--pjl-wrap`. El ajuste «cuando sea posible» solo vale para un archivo cuyo formato acepta la impresora; los demás archivos se convierten como abajo. `--render` desactiva el ajuste para una ejecución. El analizador sigue revisando el archivo como dicen los ajustes de análisis (solo avisar por defecto). La vista previa del diálogo de impresión muestra solo nuestro propio renderizado.

1. **Datos de impresora ya preparados** (PostScript, PCL, PCL XL, PWG, URF): analizados (solo aviso por defecto), luego enviados si la impresora los habla, rechazados si no.
2. **PDF, y la impresora acepta PDF**: enviado intacto; las opciones se convierten en atributos IPP (`copies`, `sides`, `media`, `print-color-mode`, `page-ranges`, ...).
3. **Imagen o texto, y la impresora acepta PDF**: envuelto en un PDF (imagen: Flate RGB, como mucho 300 ppp del papel).
4. **JPEG, y la impresora acepta `image/jpeg`** (sin PDF): enviado tal cual.
5. **Si no, renderizado** (hayro para PDF, `image` para imágenes) página a página y codificado: PWG Raster, luego URF, PCLm, PCL XL, PostScript, PCL 5, el que la impresora liste primero en ese orden. La resolución es la más cercana de la impresora a lo pedido (300 ppp normal, 600 alta, 150 borrador).
6. Nada encaja: un error que enumera lo que acepta la impresora.
7. Por IPP el trabajo se comprueba con Validate-Job antes de enviar datos; las copias van allí como atributo y, en raw, LPD y USB, dentro de los datos.

## Seguridad

- **IPPS**: rustls, TLS 1.2/1.3. Las impresoras usan certificados autofirmados, así que el SHA-256 del certificado hoja se fija en el primer uso (como `known_hosts`); la firma del handshake se sigue verificando. Un certificado cambiado es un error duro que muestra ambas huellas; sustituir un pin necesita `--trust-fingerprint` más `--replace-pin` (línea de comandos) o la casilla «He comparado» (ventana).
- **`ipp://` sin cifrar** se rechaza salvo que la impresora guardada tenga el permiso; la ventana avisa antes del primer byte; las contraseñas nunca van por ahí.
- **PJL**: solo se pueden construir `JOB` de ámbito de trabajo, `SET` (copias, doble cara, papel, resolución), `ENTER LANGUAGE` y `EOJ`; los valores se validan; consultas `INFO` de solo lectura. Sin sistema de archivos, sin `DEFAULT`, sin `INITIALIZE`, sin ajustes, sin modo experto.
- **Los archivos que se pasan tal cual** se analizan (el archivo entero, cada segmento UEL en su lenguaje; los PDF también) y se clasifican en dos clases. *Control*: PJL fuera de la lista de permitidos, operaciones PostScript con nombre sobre el disco y los parámetros del sistema de la impresora (`setsystemparams`, `startjob`, `deletefile`, `%disk` ...), comandos PCL que cambian el estado permanente. *Código dinámico*: PostScript que construye o busca código mientras se ejecuta (operadores calculados, recorridos de `dictstack` y `systemdict`, procedimientos modificados, `stopped` sobre objetos calculados, tokens binarios, un lenguaje de página desconocido). **Por defecto ambos son solo un aviso** (líneas por stderr en la línea de comandos, un banner con «detalles» en la ventana) y el archivo se envía. `--no-scan-warnings` (o el ajuste `scan_warnings = false` en `settings.toml`) desactiva el análisis y los avisos. El modo estricto opcional (`--strict-scan`, `strict_scan = true` o la casilla de los Ajustes) restablece la regla antigua: el control se rechaza salvo con `--allow-printer-control` (solo línea de comandos), el código dinámico necesita `--allow-dynamic-ps` o el diálogo de confirmación; fuera del modo estricto estas dos opciones se aceptan y no hacen nada. Los modismos conocidos de controladores en un documento DSC pasan. Una barrera heurística, no un entorno aislado, y un permiso significa que la impresora ejecuta el archivo: [SCANNER.md](SCANNER.md).
- **Impresoras y archivos hostiles**: cada analizador (IPP, cabecera y fragmentos HTTP, SNMP BER, PJL, ID de dispositivo) tiene límites de tamaño, profundidad y cantidad y se prueba por mutación; el texto de la red se limpia de caracteres de control; el renderizado de PDF tiene un presupuesto de tiempo y memoria en su propio hilo.
- Credenciales: desde un archivo, stdin o el entorno, nunca en argv, nunca en el registro. Sin telemetría.

## Estado de las piezas

- IPP: Get-Printer-Attributes, Print-Job, Validate-Job, Get-Jobs, Get-Job-Attributes, Cancel-Job, Identify-Printer; 2.0 con vuelta a 1.1; autenticación Basic solo sobre TLS.
- Raw 9100 con cierre ordenado, envoltura PJL y estado; LPD con el archivo de control, el tamaño real de los datos y un puerto de origen reservado solo cuando la impresora insiste y el proceso puede enlazarlo.
- SNMP v2c con vuelta a v1 (BER propio): consumibles, intérpretes y contador de páginas de la Printer-MIB; estado de Host Resources.

## Qué está verificado

- Verificado aquí: IPP, HTTP, fijación TLS, 9100, PJL, LPD, SNMP, fusión mDNS, planificador, analizador, renderizadores, flujos de la ventana y los presupuestos contra congelaciones, todo contra impresoras falsas en loopback (el crate testkit no se distribuye).
- **PWG Raster y URF son idénticos byte a byte a archivos que escribió CUPS** (diseño de la cabecera, codificación de filas; véase `crates/axross-printer-raster/tests`). Las constantes PWG vienen de `cups/raster-stream.c`.
- La salida PCLm se vuelve a renderizar con hayro; las etiquetas de PCL XL vienen de las tablas de dominio público de PCLParaphernalia. **PCLm, PCL XL, PCL 5 y PostScript son experimentales**: se comprueban con nuestros propios lectores y con un decodificador independiente escrito según las especificaciones (`scripts/xcheck/xcheck.py`, biblioteca estándar de Python), nunca con Ghostscript ni con una impresora.
- **No verificado**: cualquier impresora real (IPP/AirPrint en red, raw 9100/PJL, USB), el código `usbprint` de Windows, nusb en macOS, mDNS en Windows y macOS, los OID de SNMP frente a la RFC 3805, PCL XL JPEG/RLE (no implementado: filas sin comprimir), color en PCL 5 (no implementado: blanco y negro).
- Límites conocidos: sin tabla de peculiaridades, sin descubrimiento WSD, sin IPP-USB, sin SMB, sin lista de trabajos en la impresora para raw/LPD/USB, las impresoras basadas en el anfitrión (GDI/SPL/ZjStream) no se pueden manejar.

## Desarrollo

- `cargo test --workspace`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo fmt --check`.
- Catálogos de idiomas: `crates/axross-printer-core/i18n/{de,en,pl,es}.tsv`, comprobados por `scripts/kit/check_catalogs.py` (los cuatro completos, mismos marcadores, formas de plural) y por pruebas (glifos en las fuentes incluidas, ningún texto escrito a mano en la ventana, la ventana cabe en cada idioma). Los textos nuevos pasan siempre por `t!`.
- Imágenes: `AXP_SCREENSHOTS=docs/screenshots cargo test -p axross-printer-gui screenshots -- --ignored` (rasterizador por software, sin GPU); `AXP_SCREENSHOTS_CHECK=docs/screenshots` compara.
- `AXP_REF_URF=/ruta/urf_test_file_4pg.urf cargo test -p axross-printer-raster -- --ignored` comprueba URF con el archivo de referencia de 17 MB de libcupsfilters.
- Cadena de suministro: `security/` (la barrera cargo de axross, una entrada revisada por crate, antigüedad mínima de 14 días); `kit.lock` fija los módulos compartidos `diag`, `desktop-entry` e `i18n`.
- Iconos: `crates/axross-printer-gui/packaging/icons` (generados por `make_icons.py` de axross-shared).
