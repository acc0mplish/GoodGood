# Registro de cambios

[한국어](ko-KR.md) · [English](en-US.md) · **Español** · [Deutsch](de-DE.md) · [日本語](ja-JP.md) · [Français](fr-FR.md) · [Русский](ru-RU.md)

Cambios visibles para el usuario en cada versión de GoodGood. La numeración sigue el formato 2027.1.2-1: la fecha y el orden de la versión de ese día. Este archivo es una traducción del [registro de cambios en coreano](ko-KR.md), con correspondencia entrada por entrada.

## [2027.1.3-1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-6...v2027.1.3-1) - 2027-01-03

### Nuevas funciones

- Configurar el alcance de la captura de tráfico y los hosts de derivación de descifrado TLS ([10ad6c0](https://github.com/acc0mplish/GoodGood/commit/10ad6c00f1d0948c4ffff8af030fad201cfc1f3e))
- **ui:** Reorganizar la página de conexión en 3 pestañas: Conexión, Tráfico y Depuración de API ([b18ea41](https://github.com/acc0mplish/GoodGood/commit/b18ea41b755bbef41eeaf9159f677fb885652336))
- **ui:** Añadir un filtro de tipo de flujo y una insignia a la lista de tráfico ([4fc6534](https://github.com/acc0mplish/GoodGood/commit/4fc6534967f1c4e56c7c382aa80c62cf52f9bc21))
- **ui:** Añadir la visualización del flujo SSE y la visualización de eventos en tiempo real a los detalles del tráfico ([c745143](https://github.com/acc0mplish/GoodGood/commit/c745143705f742ce14b576dfc9c52df99d3bc528))
- Se añaden al apartado de conexiones el historial de conexiones finalizadas recientemente y las conexiones de grupo finalizadas ([8ca3e0b](https://github.com/acc0mplish/GoodGood/commit/8ca3e0bce79e04ee7dcef6978e64e99d9e9d4684))
- **ui:** Editar solicitudes y respuestas con puntos de interrupción de tráfico y continuar o detener ([35491f4](https://github.com/acc0mplish/GoodGood/commit/35491f41a04fbf2f647b2db34db3fdadf3d3bdfc))
- **ui:** Desglosar el tiempo del tráfico por etapas de proxy y transmisión y por motivos de finalización ([ad1a204](https://github.com/acc0mplish/GoodGood/commit/ad1a20486cd1ce46267d640fec816617a9aaa1d8))
- **ui:** Añadir un filtro de dirección y una guía de carga y recorte de páginas a la lista de tramas WebSocket ([2af844f](https://github.com/acc0mplish/GoodGood/commit/2af844fb018b7065577f98e0b0c4f122be451665))
- **ui:** Se añade una guía para verificar el estado de confianza de la CA de tráfico y para comprobar las capturas ([464b18e](https://github.com/acc0mplish/GoodGood/commit/464b18e947c511005dcdc10d07c0b31f849c7513))
- Se añaden registros de lectura y auditoría por rango de flujo de tráfico para el acceso de la IA ([1d100b8](https://github.com/acc0mplish/GoodGood/commit/1d100b872947dde9e8e2d7e85ac874aaebb6eb0a))
- Añadir el comando de copia y la visualización del proceso del cliente a las instrucciones de conexión proxy ([52935b8](https://github.com/acc0mplish/GoodGood/commit/52935b86677f38313e5233c61b246ea6d40a0e8b))
- **ui:** Añadir la opción de pausar y establecer un límite de almacenamiento para el historial en el proxy de tráfico ([5bcbdb5](https://github.com/acc0mplish/GoodGood/commit/5bcbdb5a637f5d2c4b14aefe63ff2508ccde979f))
- **ui:** Admite reglas de reescritura de tráfico y respuestas simuladas locales ([fea822a](https://github.com/acc0mplish/GoodGood/commit/fea822af0f63a0665ef9a2d622e060dc029ef5bd))
- **ui:** Editar la solicitud de tráfico, enviarla de nuevo y crear una nueva solicitud ([3ba2a6c](https://github.com/acc0mplish/GoodGood/commit/3ba2a6c511b4cfb97de744655fa5bd18b95551c3))

### Correcciones

- Rellenar los nuevos campos para inicializar la prueba de tráfico combinado ([6a49764](https://github.com/acc0mplish/GoodGood/commit/6a497649f8dbd8c69d694926828a3e5fb14e6d17))
- Rellenar los nuevos campos para inicializar la prueba de tráfico de IA fusionada ([2421c07](https://github.com/acc0mplish/GoodGood/commit/2421c0764d0ca3f1b3233781dfaa64cc8b65158d))
- Resumir las observaciones y pruebas de Clippy sobre la función de tráfico fusionada ([13b7fdf](https://github.com/acc0mplish/GoodGood/commit/13b7fdfdaa353b73028d2d7d3534bc40fec42add))
- La ruta alternativa de traducción evita que se pierdan los marcadores de posición de los enlaces ([76c921e](https://github.com/acc0mplish/GoodGood/commit/76c921ea518c9d20a1a6ae9983964c2621b20c62))
- Calcular la fecha de lanzamiento según la hora de Corea ([10101d1](https://github.com/acc0mplish/GoodGood/commit/10101d15cba2afabc52ab3cf2d6323a8a70d8a27))

## [2027.1.2-6](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-5...v2027.1.2-6) - 2027-01-02

### Nuevas funciones

- **ui:** Se añade la función de ejecutar solo las aplicaciones seleccionadas con un proxy ([ff0fcda](https://github.com/acc0mplish/GoodGood/commit/ff0fcda84082a2eb8310724d2e32869dc3340c74))

## [2027.1.2-5](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-4...v2027.1.2-5) - 2027-01-02

### Correcciones

- **ui:** Separar los programas iniciados por el Explorador de Windows en la parte superior del árbol ([2c5d7c9](https://github.com/acc0mplish/GoodGood/commit/2c5d7c9477291165047cb4ece11087104771a965))

## [2027.1.2-4](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-3...v2027.1.2-4) - 2027-01-02

### Nuevas funciones

- **ui:** Agrupa aplicaciones y servicios en el árbol de procesos para mostrar subtotales y recuentos ([86769a7](https://github.com/acc0mplish/GoodGood/commit/86769a73d1d8c8e79b6ce262770369a00712ecb4))

### Correcciones

- El sitio web permite leer el historial de cambios de las versiones con fechas y números de orden ([61cfc63](https://github.com/acc0mplish/GoodGood/commit/61cfc6324c3cc25665dd2ddf6c9657eb6f42e581)).
- Se corrigen las advertencias de Clippy de Rust 1.101 ([9b78602](https://github.com/acc0mplish/GoodGood/commit/9b786020cb72d0d3a5ba7b6d47aa177658cb42b0))
- Asegurarse de que las pruebas de las plantillas de auditoría también se limpien cuando las ejecute el administrador en el entorno de CI ([041d122](https://github.com/acc0mplish/GoodGood/commit/041d1220b698b339425d3ab087fa916ea727c4a4)).

## [2027.1.2-3](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-2...v2027.1.2-3) - 2027-01-02

### Correcciones

- **Rutas de archivo y seguimiento de enlaces**: Al abrir o escribir archivos de historial y su compresión, marcadores de energía y SMART, eventos de reglas, destinos del instalador, carpetas de evidencias y el instalador de actualizaciones se comprueban puntos de reanálisis y vínculos físicos para que GoodGood o el instalador elevados no sobrescriban otro archivo.
- **Archivos temporales y rutas de salida**: La exportación EVTX y la impresión a PDF eligen la salida en un directorio nuevo de nombre impredecible, y los ayudantes del instalador se ejecutan desde un directorio con ACL solo para administradores.
- **Proxy de tráfico**: Las líneas de cabecera y bloques y los fotogramas y mensajes fragmentados de WebSocket tienen límites de tamaño y aritmética de longitud comprobada para que un sitio malicioso no agote la memoria ni detenga el proxy. Los nombres de parámetros de consulta sensibles se ocultan aunque usen codificación porcentual o mayúsculas distintas, y los comandos curl copiados citan los valores de forma segura para PowerShell.
- **Navegador, auditoría e IPC**: Las pantallas de auditoría de PowerShell usan solo la ruta de módulos del sistema, los registros de eventos importados usan solo metadatos de proveedor locales y los informes de evidencias se abren mediante un ayudante con privilegios estándar cuando GoodGood está elevado. El puente de IA y el servicio comprueban que el proceso que responde es el mismo ejecutable de GoodGood, y un nombre de tubería del servicio ocupado se reintenta con límite.
- **Otras comprobaciones de entrada**: Se validan `WINDIR` y las rutas de fuentes alternativas, las rutas UNC del destino `/D` del instalador y de la búsqueda de bloqueos de archivo; se comprueban los identificadores `HDROP` soltados y los disparadores de fórmulas en celdas de lista copiadas. La compilación del sitio web verifica la firma del ejecutable portátil.

## [2027.1.2-2](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-1...v2027.1.2-2) - 2027-01-02

### Nuevas funciones

- **Menú de archivos del Explorador**: Solo en PC cliente con Windows 10 y 11, añade «Buscar procesos que usan este archivo» al menú contextual del Explorador para archivos y carpetas y abre la ruta seleccionada en el diálogo de archivos en uso de GoodGood. Windows Server no recibe la entrada de menú, y al desactivar la opción o desinstalar se elimina solo lo añadido para el usuario actual. ([#136](https://github.com/acc0mplish/GoodGood/issues/136))
- **Ajustes modificados**: La vista de ajustes modificados de la página de configuración muestra solo los ajustes que difieren de sus valores predeterminados, con el valor actual, el predeterminado y la categoría; permite abrir el ajuste correspondiente o restablecer un elemento o todos. ([#137](https://github.com/acc0mplish/GoodGood/issues/137))
- **Atajos de audio**: Atajos globales opcionales silencian todos los micrófonos a la vez y restauran el estado anterior de cada dispositivo, o recorren los dispositivos de reproducción y grabación predeterminados. El resultado se muestra en un aviso que no quita el foco. ([#138](https://github.com/acc0mplish/GoodGood/issues/138))
- **Editor de variables de entorno**: Edita variables de entorno de usuario y sistema y PATH con validación, copias automáticas antes de guardar y restauración desde copias. Las variables de sistema piden UAC solo al guardar y los procesos nuevos reciben el cambio. ([#139](https://github.com/acc0mplish/GoodGood/issues/139))
- **Editor de hosts**: Edita el archivo hosts conservando comentarios, codificación y finales de línea, valida cada línea y guarda copias automáticas antes de escribir. La escritura pide UAC y avisa si el archivo cambió fuera de GoodGood. ([#140](https://github.com/acc0mplish/GoodGood/issues/140))
- **Comportamiento de notificaciones**: La sección Notificaciones de la configuración controla el sonido de las notificaciones, si se retienen mientras otra aplicación está en pantalla completa y cuánto tiempo permanecen visibles los avisos. ([#141](https://github.com/acc0mplish/GoodGood/issues/141))
- **Copias automáticas de ajustes**: Los ajustes se copian automáticamente antes de cambiar de perfil, importar ajustes o actualizar, y la página de configuración muestra las copias con fecha, motivo y versión para restaurarlas. ([#142](https://github.com/acc0mplish/GoodGood/issues/142))
- **Indicador de actualización**: Mientras hay una actualización disponible, descargándose o lista, aparece un punto circular en el icono de la bandeja y en el de configuración; las versiones omitidas no muestran el punto. ([#143](https://github.com/acc0mplish/GoodGood/issues/143))

### Correcciones

- **Puerto del proxy de tráfico**: Si el puerto del proxy de tráfico ya está en uso, se inicia automáticamente en el siguiente puerto libre y se muestra el puerto real.
- **Árbol de procesos**: La vista de árbol se abre completamente expandida por defecto para que los procesos hijos no queden ocultos.
- **Salud de hosts de tráfico**: La lista de salud de hosts se muestra como tabla alineada y ofrece un botón para volver de un host seleccionado a todos los hosts.

## [2027.1.2-1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.1...v2027.1.2-1) - 2027-01-01

### Correcciones

- **Visualización de versión**: Los números de versión muestran la fecha y el orden del lanzamiento de ese día (por ejemplo, `2027.1.2-1`), y la comprobación de actualizaciones y la detección de versiones estables siguen el mismo formato.

## [2027.1.1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.0...v2027.1.1) - 2027-01-01

### Nuevas funciones

- **Resumen de auditoría de seguridad**: Coloque las cifras de cumplimiento, vulnerables, comprobación manual y remediables junto a la tarjeta Historial y informes en una fila. La tarjeta muestra el criterio, la última comprobación con su privilegio, el cambio de cumplimiento respecto a la anterior y los botones Guardar informe, Deshacer acciones y Ver historial; Ver historial reúne comprobaciones, acciones e informes guardados recientes. ([#123](https://github.com/acc0mplish/GoodGood/issues/123), [#124](https://github.com/acc0mplish/GoodGood/issues/124))
- **Unidades de capacidad de disco**: Elija en Datos e historial la unidad para volúmenes de disco, tamaño del historial guardado y uso por carpeta entre Automático, MB, MiB, GB y GiB. ([#130](https://github.com/acc0mplish/GoodGood/issues/130))
- **Excepciones en la auditoría de seguridad**: Muestre una insignia de Excepción en los elementos con motivo de excepción de la lista completa y retírela al borrar el motivo. ([#128](https://github.com/acc0mplish/GoodGood/issues/128))

### Correcciones

- **Acciones y salida de la auditoría**: Separe las acciones automáticas de los elementos de comprobación manual en la revisión e indique cuándo no hay elementos seleccionados para aplicar. Quite el botón Imprimir y omita el campo de motivo de excepción en el informe HTML cuando esté vacío. ([#125](https://github.com/acc0mplish/GoodGood/issues/125), [#126](https://github.com/acc0mplish/GoodGood/issues/126), [#127](https://github.com/acc0mplish/GoodGood/issues/127))
- **Informe XLSX**: Guarde como texto las hojas de resumen, resultados por elemento e historial de acciones, omita las columnas sin valores y rellene las celdas vacías con `-` para alinear las columnas. Las imágenes de evidencia quedan solo en la carpeta del informe y en HTML, PDF y HWPX.
- **Configuración y diálogos**: Corrija el título y la descripción traducidos del atajo de cierre forzado en Inicio y área de notificación, y haga que se abran los diálogos de historial de alertas e instantánea del estado del sistema. ([#129](https://github.com/acc0mplish/GoodGood/issues/129), [#131](https://github.com/acc0mplish/GoodGood/issues/131), [#135](https://github.com/acc0mplish/GoodGood/issues/135))
- **Procesos y tráfico**: Contraiga de forma predeterminada la lista de subprocesos de los detalles del proceso, elimine su columna de nombre y limite su altura con desplazamiento al expandirla. Inicie el proxy de tráfico con el puerto guardado o predeterminado cuando el campo esté vacío tras detenerlo. ([#133](https://github.com/acc0mplish/GoodGood/issues/133), [#134](https://github.com/acc0mplish/GoodGood/issues/134))
- **Limpieza de la página Resumen**: Quite Resumen de la navegación y de las páginas de inicio, y abra en Procesos el inicio guardado como Resumen. ([#132](https://github.com/acc0mplish/GoodGood/issues/132))

## [2027.1.0](https://github.com/acc0mplish/GoodGood/compare/v2026.12.5...v2027.1.0) - 2027-01-01

### Nuevas funciones

- **Actualización portátil**: La versión portátil descarga automáticamente las versiones nuevas y las instala al salir. Tras actualizar, inicia la versión nueva por separado para que no pase a la instancia existente, y puede desactivar la instalación automática al salir en Configuración.
- **Lista y árbol de procesos**: Seleccione varios procesos y aplique Finalizar tarea, Modo de eficiencia, Prioridad o Suspender a la vez. Ajuste la profundidad de plegado automático del árbol, muestre los totales de los descendientes en los padres plegados y use búsqueda exacta, `/regex/` y ayuda de calificadores. ([#96](https://github.com/acc0mplish/GoodGood/issues/96), [#101](https://github.com/acc0mplish/GoodGood/issues/101), [#102](https://github.com/acc0mplish/GoodGood/issues/102), [#107](https://github.com/acc0mplish/GoodGood/issues/107))
- **Subprocesos en los detalles del proceso**: Los detalles del proceso muestran la lista de subprocesos con su uso de CPU, prioridad y estado. Al cerrar los detalles se deja de leer los subprocesos. ([#112](https://github.com/acc0mplish/GoodGood/issues/112))
- **Monitores y bandeja**: Coloque el monitor de la barra de tareas en un monitor secundario y ajuste el contraste del texto, los colores y una franja de fondo. Elija por métrica el nombre, color, decimales, alineación y formato usado/total, y añada como métricas el uso de núcleos P/E/LP E, el uso por motor de GPU y el uso de volúmenes. Muestre cualquier métrica como temperatura, VRAM, disco o batería en el icono numérico de la bandeja y los procesos principales en el monitor de escritorio y la tarjeta al pasar el ratón. ([#98](https://github.com/acc0mplish/GoodGood/issues/98), [#104](https://github.com/acc0mplish/GoodGood/issues/104), [#106](https://github.com/acc0mplish/GoodGood/issues/106), [#109](https://github.com/acc0mplish/GoodGood/issues/109), [#110](https://github.com/acc0mplish/GoodGood/issues/110), [#114](https://github.com/acc0mplish/GoodGood/issues/114), [#115](https://github.com/acc0mplish/GoodGood/issues/115))
- **Rendimiento, historial y configuración**: Elija el panel General como página de inicio y añada un mapa de árbol del uso de memoria y el plegado de procesadores lógicos por tipo de núcleo y grupo de caché L3. Muestre una insignia de tendencia de crecimiento de memoria en la lista de procesos del historial, consulte las dependencias de servicios y detenga los servicios dependientes juntos, y examine el uso por carpeta de un volumen. Guarde y cambie perfiles con presets de Trabajo, Juegos, Ahorro de energía y Servidor. ([#92](https://github.com/acc0mplish/GoodGood/issues/92), [#97](https://github.com/acc0mplish/GoodGood/issues/97), [#99](https://github.com/acc0mplish/GoodGood/issues/99), [#100](https://github.com/acc0mplish/GoodGood/issues/100), [#103](https://github.com/acc0mplish/GoodGood/issues/103), [#111](https://github.com/acc0mplish/GoodGood/issues/111), [#113](https://github.com/acc0mplish/GoodGood/issues/113))
- **Diagnóstico de tráfico**: Divida cada solicitud de tráfico en fases de resolución de nombre, conexión, TLS, primera respuesta y descarga del cuerpo para mostrar el cuello de botella, y convierta fallos, 5xx repetidos, respuestas lentas y certificados próximos a caducar en tarjetas de diagnóstico con evidencia y certeza. Resuma la tasa de errores y la latencia P50/P95/P99 por dominio y guarde una línea base sin contenido para juzgar cambios. Añada servicios conocidos, ocultación de datos sensibles, reglas de diagnóstico del usuario, JSON estructurado y herramientas de acceso de IA de solo lectura. ([#116](https://github.com/acc0mplish/GoodGood/issues/116), [#117](https://github.com/acc0mplish/GoodGood/issues/117), [#118](https://github.com/acc0mplish/GoodGood/issues/118), [#119](https://github.com/acc0mplish/GoodGood/issues/119), [#120](https://github.com/acc0mplish/GoodGood/issues/120), [#121](https://github.com/acc0mplish/GoodGood/issues/121), [#122](https://github.com/acc0mplish/GoodGood/issues/122))
- **Alertas ocultas**: Si ocurre una alerta con la ventana oculta o minimizada, muestre un globo de la bandeja que abre la página Rendimiento al hacer clic. Durante las horas de silencio, registre la alerta solo en el historial, sin avisos ni globos. ([#105](https://github.com/acc0mplish/GoodGood/issues/105))

## [2026.12.5](https://github.com/acc0mplish/GoodGood/compare/v2026.12.4...v2026.12.5) - 2026-12-31

### Nuevas funciones

- **Acceso y acciones de IA**: El cuadro de confirmación de acciones de IA muestra el tiempo restante y se cierra al expirar, muestra el valor actual junto al cambio y, al finalizar procesos, pone el foco en Rechazar con la etiqueta de irreversible. Los ajustes de Acceso de IA permiten reconectar tras un fallo y ver las consultas recientes, y avisan cuando llega una propuesta con GoodGood oculto. ([#76](https://github.com/acc0mplish/GoodGood/issues/76), [#77](https://github.com/acc0mplish/GoodGood/issues/77), [#78](https://github.com/acc0mplish/GoodGood/issues/78), [#79](https://github.com/acc0mplish/GoodGood/issues/79), [#80](https://github.com/acc0mplish/GoodGood/issues/80), [#84](https://github.com/acc0mplish/GoodGood/issues/84))
- **Lista de procesos**: Fije procesos arriba o muestre solo los fijados, use chips de condiciones rápidas (administrador, sin firma, uso de red, coincide con una regla) para resaltar u ocultar filas, y guarde presets con nombre de búsqueda, orden y columnas. ([#86](https://github.com/acc0mplish/GoodGood/issues/86), [#87](https://github.com/acc0mplish/GoodGood/issues/87), [#94](https://github.com/acc0mplish/GoodGood/issues/94))
- **Inspección de procesos**: La pestaña Conexiones y sockets se suma a subprocesos, identificadores, módulos, memoria y entorno y muestra los sockets en escucha y conectados del proceso. ([#88](https://github.com/acc0mplish/GoodGood/issues/88))
- **Umbrales de uso, bandeja y alertas**: Defina en un solo lugar los umbrales de precaución y peligro de CPU, GPU, memoria, disco y red para que compartan color de tabla, alertas y líneas del gráfico, con intensidad del énfasis. El icono de bandeja elige la métrica. Las alertas se silencian durante una hora o la sesión y ofrecen finalizar el proceso principal, añadir una regla o abrir una página; la temperatura de CPU elige media o núcleo más caliente. ([#89](https://github.com/acc0mplish/GoodGood/issues/89), [#90](https://github.com/acc0mplish/GoodGood/issues/90), [#91](https://github.com/acc0mplish/GoodGood/issues/91))
- **Historial y gráficos**: Con Mayús+arrastrar en el gráfico de historial vea mínimo, media, máximo y horas del tramo elegido y los tramos sobre el umbral; active o desactive la cuadrícula del gráfico. ([#93](https://github.com/acc0mplish/GoodGood/issues/93), [#95](https://github.com/acc0mplish/GoodGood/issues/95))
- **Guardado de informes**: Confirme la ruta final, el contenido y si incluye valores originales antes de guardar, edite el nombre de la subcarpeta y, al terminar, vea el estado y tamaño por formato, avisos de fuentes ausentes y botones para abrir HTML, PDF y HWPX. ([#82](https://github.com/acc0mplish/GoodGood/issues/82), [#83](https://github.com/acc0mplish/GoodGood/issues/83))
- **Todos los canales de registro**: Expanda los canales no leídos para ver nombres y motivos y vaya a los ajustes de permisos o ejecute como administrador. ([#81](https://github.com/acc0mplish/GoodGood/issues/81))
- **Sitio web**: El sitio se sirve en GitHub Pages, y el recorrido de demo de inicio añade capítulos de Acceso de IA y acciones de proceso, reproducir solo este capítulo y la cobertura actual. ([#85](https://github.com/acc0mplish/GoodGood/issues/85))

### Correcciones

- **Imágenes de informes HWPX**: Corregidas las imágenes que no se veían en Hancom Office en informes HWPX ajustando el recorte, la transparencia, el centro de rotación y el nodo de texto vacío.
- **Evidencia de pantallas de auditoría**: PC-05 captura solo los servicios en ejecución como lista de una pantalla, PC-06 resume cantidad de programas y candidatos a mensajería, PC-09 recorta alrededor de la casilla y PC-12 adjunta una pantalla de inicio de sesión automático.
- **Textos del sitio**: Corregidos los textos de espera, comparación de curvas y estadísticas de contribución que mostraban código en lugar de números.
## [2026.12.4](https://github.com/acc0mplish/GoodGood/compare/v2026.12.3...v2026.12.4) - 2026-12-31

### Nuevas funciones

- **Guardado de informes**: El menú de guardado ahora es una sola acción «Guardar informe…» que escribe informes HTML, CSV, JSON, PDF, HWPX y XLSX en la carpeta elegida junto con las evidencias por elemento, las pantallas adjuntas y capturadas, las comparaciones antes y después y los registros relacionados. El guardado de evidencias desde la línea de comandos usa los mismos formatos. ([#71](https://github.com/acc0mplish/GoodGood/issues/71))
- **Filtros de registros**: Los filtros de canal y nivel de la página Registros añaden opciones «Todo» para ver a la vez todos los canales legibles, todos los niveles y los resultados de auditoría de seguridad.
- **Acceso de IA**: Los ajustes pueden permitir que los clientes de IA consulten GoodGood mediante un servidor MCP de solo lectura sobre stdio. Pueden leer procesos, servicios, elementos de inicio, el historial y el historial de procesos, los sensores de hardware y el espacio libre de los volúmenes; la página de ajustes muestra el estado de conexión y los comandos de configuración del cliente. ([#72](https://github.com/acc0mplish/GoodGood/issues/72), [#73](https://github.com/acc0mplish/GoodGood/issues/73), [#74](https://github.com/acc0mplish/GoodGood/issues/74))
- **Acciones de proceso de IA**: Cuando un cliente de IA propone cambiar el modo de eficiencia, la prioridad (excepto tiempo real) o la afinidad de CPU, o finalizar un solo proceso, GoodGood muestra un cuadro de confirmación y el puente `--mcp` lo ejecuta solo tras aceptarlo. Los dos interruptores de permiso de Ajustes están apagados de forma predeterminada y GoodGood vuelve a comprobar el PID, la hora de inicio y la ruta antes de ejecutar. ([#75](https://github.com/acc0mplish/GoodGood/issues/75))

### Correcciones

- **Icono de la barra de tareas**: Se corrigió que el icono fijado en la barra de tareas siguiera mostrando el icono anterior tras una actualización. Al iniciar, se actualizan los accesos directos fijados con el icono del nuevo ejecutable.
## [2026.12.3](https://github.com/acc0mplish/GoodGood/compare/v2026.12.2...v2026.12.3) - 2026-12-30

### Cambios incompatibles

- **Servicio con privilegios**: El protocolo del servicio sube a la versión 14 para incluir el límite de uso de CPU de las reglas de procesos. El instalador actualiza el servicio junto con la aplicación; si solo se sustituye el ejecutable portátil, reinstale el servicio con privilegios en Configuración → Permisos.

### Nuevas funciones

- **Paleta de comandos**: Pulse Ctrl+K en cualquier página para buscar y ejecutar páginas, procesos en ejecución, servicios, puertos a la escucha, ajustes y comandos principales. Se maneja con flechas, Enter y Esc sin interferir con la búsqueda Ctrl+F. ([#45](https://github.com/acc0mplish/GoodGood/issues/45))
- **Lista de procesos**: El selector de ventana permite señalar una ventana en pantalla para encontrar su proceso propietario. Los procesos recién iniciados y recién cerrados se resaltan brevemente, y se muestran la columna de puertos a la escucha y las insignias de estado del archivo (ausente del disco, temporal sin firma). ([#46](https://github.com/acc0mplish/GoodGood/issues/46), [#47](https://github.com/acc0mplish/GoodGood/issues/47), [#55](https://github.com/acc0mplish/GoodGood/issues/55), [#70](https://github.com/acc0mplish/GoodGood/issues/70))
- **Inspección de procesos**: Se abre como panel acoplado bajo la lista en lugar de un diálogo modal para comparar procesos. Añade la pestaña de variables de entorno, reproducción de audio con silencio y volumen, y cálculo, copia y enlace de consulta externa del SHA-256 del ejecutable. ([#48](https://github.com/acc0mplish/GoodGood/issues/48), [#61](https://github.com/acc0mplish/GoodGood/issues/61), [#63](https://github.com/acc0mplish/GoodGood/issues/63), [#64](https://github.com/acc0mplish/GoodGood/issues/64))
- **Reglas de procesos**: Las reglas admiten un límite de uso de CPU (10–95%) aplicado mediante un objeto de trabajo de Windows. ([#60](https://github.com/acc0mplish/GoodGood/issues/60))
- **Historial**: Arrastre sobre las curvas para ampliar un intervalo y use Ctrl+rueda o las teclas +/− para ampliar o reducir el eje temporal. El intervalo ampliado se aplica de forma coherente a la consulta de momento y a la exportación CSV. ([#50](https://github.com/acc0mplish/GoodGood/issues/50))
- **Rendimiento**: Muestra los valores mínimo y máximo de la sesión por sensor con botones de reinicio, la lista de procesos que usan la GPU seleccionada y, en la vista de disco, barras de uso por volumen con avisos de poco espacio. ([#53](https://github.com/acc0mplish/GoodGood/issues/53), [#54](https://github.com/acc0mplish/GoodGood/issues/54), [#66](https://github.com/acc0mplish/GoodGood/issues/66))
- **Discos y dispositivos**: Los detalles del disco añaden la copia del resumen SMART y el historial de cambios diarios; la página de dispositivos diagnostica paquetes antiguos y duplicados de DriverStore y su espacio ocupado. ([#67](https://github.com/acc0mplish/GoodGood/issues/67), [#68](https://github.com/acc0mplish/GoodGood/issues/68))
- **Conexiones**: Las conexiones se agrupan por aplicación o proceso y las conexiones recién abiertas se resaltan brevemente. ([#52](https://github.com/acc0mplish/GoodGood/issues/52))
- **Registros**: Abra varios archivos .evtx combinados por orden temporal, cambie la zona horaria mostrada y guarde preajustes de filtros. Los registros de texto añaden una lista dividida de líneas coincidentes, marcadores de línea y varios resaltadores. ([#56](https://github.com/acc0mplish/GoodGood/issues/56), [#57](https://github.com/acc0mplish/GoodGood/issues/57))
- **Tráfico**: Importe archivos .har para verlos sin conexión, reenvíe solicitudes y compare encabezados y cuerpos de dos solicitudes. ([#58](https://github.com/acc0mplish/GoodGood/issues/58))
- **Contenedores**: Los contenedores se agrupan por proyecto de Compose y un panel de detalles de solo lectura muestra puertos, montajes, redes, política de reinicio y uso reciente. ([#59](https://github.com/acc0mplish/GoodGood/issues/59))
- **Alertas y escritorio**: Añade alertas de umbral de recursos con duración mínima e historial de alertas, un temporizador de mantenimiento despierto y la ocultación automática del monitor de escritorio mientras se ejecuta una aplicación a pantalla completa. El atajo global opcional para cerrar la aplicación en primer plano está desactivado de forma predeterminada. ([#51](https://github.com/acc0mplish/GoodGood/issues/51), [#62](https://github.com/acc0mplish/GoodGood/issues/62), [#49](https://github.com/acc0mplish/GoodGood/issues/49), [#69](https://github.com/acc0mplish/GoodGood/issues/69))
- **Instantánea del estado del sistema**: Compare una instantánea de referencia con el estado actual para ver elementos de inicio, servicios, puertos a la escucha y procesos añadidos, eliminados o cambiados, y guarde o cargue instantáneas en JSON. ([#65](https://github.com/acc0mplish/GoodGood/issues/65))

### Correcciones

- **Informe de auditoría**: Guardar e imprimir el informe incluye las pantallas adjuntas y las capturas de Windows, y las acciones de guardado se unifican en un solo menú. Los elementos vulnerables y de comprobación manual admiten un motivo de excepción, y se corrigen el bloqueo de la impresión y la vuelta desde la vista de un elemento de registro.
- **Imágenes de evidencia**: La marca de agua se reduce a tres marcas en diagonal, y los diálogos de guardado aparecen sobre la ventana principal y funcionan en el segundo guardado.
- **Revisión de acciones**: El diálogo de revisión de acciones es un 30% más ancho para dar más espacio a la lista y a los valores anteriores y posteriores.

## [2026.12.2](https://github.com/acc0mplish/GoodGood/compare/v2026.12.1...v2026.12.2) - 2026-12-29

### Nuevas funciones

- **Página de dispositivos**: Muestra por tipo los dispositivos conectados, los problemas de controladores y la información de placa base, BIOS, CPU y módulos de memoria, y compara las velocidades actuales y admitidas de USB y PCIe para detectar conexiones lentas. Permite filtrar y ordenar elementos, abrir el Administrador de dispositivos y copiar identificadores de hardware. ([#35](https://github.com/acc0mplish/GoodGood/issues/35), [#36](https://github.com/acc0mplish/GoodGood/issues/36), [#37](https://github.com/acc0mplish/GoodGood/issues/37), [#38](https://github.com/acc0mplish/GoodGood/issues/38))
- **Estructura y registro de dispositivos**: Muestra controladores, concentradores, puertos y dispositivos en forma de árbol, junto con los puertos USB vacíos y el registro de desconexiones de unidades de almacenamiento externas. El registro se activa en Configuración, se conserva 30 días y permite ir al mismo dispositivo en las páginas de Rendimiento y Registros. ([#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **Exportación de la lista de dispositivos**: Guarda la lista de dispositivos en CSV o HTML y muestra o guarda la misma lista en servidores sin escritorio con `--cli devices`. Los números de serie, las direcciones Bluetooth, los nombres de equipo y los nombres puestos por el usuario se omiten de forma predeterminada. ([#39](https://github.com/acc0mplish/GoodGood/issues/39))
- **Corrección de auditoría**: Desde el menú o los detalles de un elemento de auditoría se abre una ventana de revisión para aplicar o deshacer solo ese elemento. La función de corrección se incluye de forma predeterminada en las versiones distribuidas. Los elementos comprobados manualmente también se pueden corregir tras confirmar un aviso. ([#34](https://github.com/acc0mplish/GoodGood/issues/34), [#43](https://github.com/acc0mplish/GoodGood/issues/43))
- **Exportación e importación de configuración**: Exporta e importa en un archivo `.json` la configuración y la organización de pantallas cambiadas, también desde la línea de comandos. Los cambios se aplican a la pantalla actual al terminar la importación. ([#18](https://github.com/acc0mplish/GoodGood/issues/18))
- **Ubicaciones de inicio**: Muestra tareas programadas y ubicaciones de inicio automático avanzadas como RunOnce, Winlogon, AppInit_DLLs y opciones de ejecución de imágenes en modo de solo lectura. ([#20](https://github.com/acc0mplish/GoodGood/issues/20), [#32](https://github.com/acc0mplish/GoodGood/issues/32))
- **Gestión del historial**: Exporta el historial del sistema y de procesos de un periodo elegido en dos archivos CSV y comprime en segundo plano los archivos de días anteriores para reducir el uso de disco. ([#21](https://github.com/acc0mplish/GoodGood/issues/21), [#33](https://github.com/acc0mplish/GoodGood/issues/33))
- **Firmas de procesos y volcados de memoria**: Muestra el estado de la firma digital del ejecutable en la tabla y los detalles de procesos y permite crear y guardar volcados de memoria de procesos. ([#19](https://github.com/acc0mplish/GoodGood/issues/19), [#22](https://github.com/acc0mplish/GoodGood/issues/22))
- **Servicios y detalles de red**: Distingue los controladores del núcleo en la página de Servicios y muestra la longitud de prefijo de subred, la puerta de enlace predeterminada y los servidores DNS en los detalles de red. Los discos iSCSI muestran el tipo de conexión correcto. ([#23](https://github.com/acc0mplish/GoodGood/issues/23), [#30](https://github.com/acc0mplish/GoodGood/issues/30), [#31](https://github.com/acc0mplish/GoodGood/issues/31))
- **Recopilación durante la suspensión**: Detiene la recopilación durante Modern Standby y la reanuda al despertar. No se detiene en sesiones de Escritorio remoto. ([#17](https://github.com/acc0mplish/GoodGood/issues/17))
- **Configuración y textos de ayuda**: Coloca las tarjetas de configuración en dos columnas en ventanas anchas y acorta los textos de ayuda largos, moviendo los detalles a información sobre herramientas. ([#1](https://github.com/acc0mplish/GoodGood/issues/1), [#2](https://github.com/acc0mplish/GoodGood/issues/2))

- **Formatos del informe de auditoría**: Guarda los resultados de la auditoría de seguridad en seis formatos —HTML, JSON, CSV, PDF, HWPX y XLSX— y los imprime. Los informes pueden incluir imágenes de evidencia por elemento y capturas adjuntas tomadas o proporcionadas, y usan los mismos colores y estructura que el informe HTML. Al elegir Pretendard o Freesentation en la opción de fuente de Configuración, se aplica la misma fuente a la pantalla y a los informes.
### Correcciones

- **Navegación entre pantallas**: Añade un botón de resumen en la vista de elementos de auditoría y permite a la página de Registros volver a su vista principal mediante el selector de vistas tras abrir un elemento. ([#41](https://github.com/acc0mplish/GoodGood/issues/41), [#42](https://github.com/acc0mplish/GoodGood/issues/42))
- **Servicio con privilegios**: Refuerza la verificación del llamador y el tratamiento de limpieza y recuperación del servicio. ([#10](https://github.com/acc0mplish/GoodGood/issues/10))
- **Sensores del núcleo**: Corrige el bloqueo de todo el sistema al detectar sensores en algunas placas base y el tamaño incorrecto de la tabla AMD SMU. ([#5](https://github.com/acc0mplish/GoodGood/issues/5), [#11](https://github.com/acc0mplish/GoodGood/issues/11))
- **Discos sin respuesta**: Corrige que un disco sin respuesta detuviera toda la recopilación. ([#8](https://github.com/acc0mplish/GoodGood/issues/8))
- **Ventanas y cierre**: Corrige el estado sin respuesta al cerrar con una ventana abierta, el aumento de identificadores mientras el compositor de escritorio está detenido y el cuadro de diálogo de archivos oculto que bloqueaba la ventana principal. ([#7](https://github.com/acc0mplish/GoodGood/issues/7), [#24](https://github.com/acc0mplish/GoodGood/issues/24), [#25](https://github.com/acc0mplish/GoodGood/issues/25))
- **Inicio elevado y sesiones no interactivas**: Corrige el cierre anormal en sesiones sin escritorio y la imposibilidad de abrir carpetas o documentos al iniciar una nueva tarea con privilegios de administrador. ([#6](https://github.com/acc0mplish/GoodGood/issues/6), [#15](https://github.com/acc0mplish/GoodGood/issues/15))
- **Reinicio del servicio**: Reinicia el servicio automáticamente tras una parada inesperada e impide que el servicio anterior reviva durante la actualización o desinstalación. ([#16](https://github.com/acc0mplish/GoodGood/issues/16))
- **Recopilación de red por proceso para varios usuarios**: Corrige que la recopilación de red por proceso se cortara entre usuarios cuando varios usuarios ejecutan GoodGood como administrador. ([#14](https://github.com/acc0mplish/GoodGood/issues/14))
- **Visualización de programas de inicio**: Corrige que se ocultaran las entradas tras elementos muy largos y que se cortaran valores grandes y rutas de comando largas. ([#12](https://github.com/acc0mplish/GoodGood/issues/12))
- **Privacidad en registros de diagnóstico y archivos de configuración**: Evita que los nombres de cuenta, nombres de equipo y números de serie de dispositivos aparezcan en rutas de registros de diagnóstico y en archivos de exportación e importación de configuración. ([#13](https://github.com/acc0mplish/GoodGood/issues/13), [#18](https://github.com/acc0mplish/GoodGood/issues/18))
- **Visualización de hardware**: Corrige la falta de temperaturas en algunos discos NVMe y SATA y el ventilador detenido de una tarjeta gráfica mostrado como 0 RPM. ([#27](https://github.com/acc0mplish/GoodGood/issues/27), [#28](https://github.com/acc0mplish/GoodGood/issues/28), [#29](https://github.com/acc0mplish/GoodGood/issues/29))
- **Estado de red de procesos**: Muestra el motivo cuando falla la recopilación de red por proceso y reanuda la recopilación cuando se libera un espacio de sesión de seguimiento. ([#26](https://github.com/acc0mplish/GoodGood/issues/26))
- **Exportación de la lista de dispositivos**: Iguala los grupos de dispositivos y los recuentos entre la pantalla, los archivos guardados y la salida de la línea de comandos; anota la hora de lectura y el modelo Bluetooth en los archivos guardados; y no juzga la velocidad de memoria en máquinas virtuales. ([#36](https://github.com/acc0mplish/GoodGood/issues/36), [#37](https://github.com/acc0mplish/GoodGood/issues/37), [#39](https://github.com/acc0mplish/GoodGood/issues/39), [#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **Importación de configuración, inicio y exportación de historial**: Aplica la configuración importada a la pantalla actual al instante, mantiene las consultas de programas de inicio dentro del límite de tiempo en rutas de red e intercambia juntos los dos archivos de exportación del historial. ([#18](https://github.com/acc0mplish/GoodGood/issues/18), [#20](https://github.com/acc0mplish/GoodGood/issues/20), [#32](https://github.com/acc0mplish/GoodGood/issues/32), [#33](https://github.com/acc0mplish/GoodGood/issues/33))
- **Seguridad de dependencias**: Actualiza heapless, serde_json y url a versiones que corrigen avisos de seguridad. ([#9](https://github.com/acc0mplish/GoodGood/issues/9))
- **Capturas de evidencia de auditoría**: Toma automáticamente las pantallas de Windows de PC-06, PC-07, PC-09, PC-10, PC-13, PC-14 y PC-17, y centra la fila seleccionada en las listas.
- **Actualizaciones**: La comprobación y descarga de actualizaciones se conectan directamente a GitHub y se han eliminado los ajustes de proxy de aceleración. Si no se encuentra la información de actualización, se muestra una explicación en lugar de un error HTTP.
- **Puerto del proxy de tráfico**: El campo de puerto ahora lee correctamente el puerto de una dirección (`127.0.0.1:8080`) o de valores guardados antiguos, y el puerto predeterminado cambió a 4663. Se puede usar cualquier puerto entre 1 y 65535.

### Limitaciones conocidas

- **Corrección de vulnerabilidades**: La corrección solo cambia y deshace ajustes de seguridad; no instala actualizaciones de Windows. Aplicar y deshacer cambios todavía no se ha probado en un servidor real ni en una máquina virtual. ([#34](https://github.com/acc0mplish/GoodGood/issues/34))
- **Página de dispositivos**: Las notificaciones reales de conexión y desconexión, el registro de desconexiones tras suspensión o desenchufado y el juicio de velocidad en máquinas virtuales y hardware variado aún deben verificarse en un entorno real. ([#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **Windows Server**: Las páginas de auditoría, Registros y Dispositivos solo se han probado en Windows 11. Windows Server y los entornos de dominio aún no se han probado.
- **Docker en WSL**: Los motores de Docker que se ejecutan dentro de WSL no se muestran.

## 2026.12.1 - 2026-12-27

### Nuevas funciones

- **Página Registros**: Muestra los registros de eventos de Windows como Eventos clave, Agrupado y Todos los eventos. Permite filtrar por nivel, período, ID, origen y texto, o seleccionar un intervalo en las barras de tiempo. GoodGood solo lee los registros. ([1d29137](https://github.com/acc0mplish/GoodGood/commit/1d29137cd36fb7dc4836eb566763fe1695a8bd84))
- **Explicación de eventos**: Al seleccionar un evento se muestran su mensaje, sus campos, el XML y el significado de los códigos de error. Las cuentas y direcciones del registro de seguridad permanecen ocultas hasta que se elige mostrarlas. ([7bef317](https://github.com/acc0mplish/GoodGood/commit/7bef317ad4e9c129bac6690441c67df50901e4e0))
- **Eventos en directo y archivos de registro**: Muestra los eventos nuevos en directo. Abre archivos `.evtx` guardados, registros de instalación de Windows y registros de texto, y guarda los eventos como CSV o `.evtx`. ([ed9d3c4](https://github.com/acc0mplish/GoodGood/commit/ed9d3c4105090362e32d6af8f642ee958d9c4c43), [5d4bde9](https://github.com/acc0mplish/GoodGood/commit/5d4bde92914b37524bec01e69055e1cebce05986), [4676ea4](https://github.com/acc0mplish/GoodGood/commit/4676ea4b237667cd44f6ee037180dc578b252e54))
- **Ver registros relacionados**: Abre los eventos relacionados directamente desde un servicio, un proceso o un elemento de la auditoría de seguridad. ([1fe12d0](https://github.com/acc0mplish/GoodGood/commit/1fe12d02f6b92098476f37b2382db63dbcf6bfc0))
- **Página Auditoría de seguridad**: Comprueba 64 elementos de Windows Server o 18 elementos de PC según los criterios KISA 2026. Solo lee la configuración. Si se necesitan derechos de administrador, GoodGood se reinicia y continúa la auditoría. ([85fed03](https://github.com/acc0mplish/GoodGood/commit/85fed0353a346f44b412952b40d8ac1f5e2f4fc4), [637bdee](https://github.com/acc0mplish/GoodGood/commit/637bdee96849f083d22c15c4c3022911d9d512bd))
- **Guardar evidencias**: Guarda los resultados como una imagen por elemento, pantallas de configuración de Windows, un resumen de registros relacionados, informes HTML y CSV y una lista SHA-256. Las imágenes muestran el nombre del equipo y la hora en una barra de título o una marca de agua. ([d365c81](https://github.com/acc0mplish/GoodGood/commit/d365c816d80580914cdbfaee6e19a9a8c5b21988), [a2102ce](https://github.com/acc0mplish/GoodGood/commit/a2102ce71ab9ad67a371e3daf4dc1c6b91ab13b2), [576f903](https://github.com/acc0mplish/GoodGood/commit/576f903a649fc6f74665983a0589ff027df34c09), [3e9c5ac](https://github.com/acc0mplish/GoodGood/commit/3e9c5ac2a0acd832bc1dc67d79b31b83e142a72d))
- **Vista Tráfico**: La página Conexiones muestra las solicitudes y respuestas HTTP, HTTPS y WebSocket que pasan por el proxy de GoodGood y las exporta como HAR. La lista de conexiones tiene nuevos filtros y detalles. ([0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a))
- **Línea de comandos**: `goodgood.exe --cli` ofrece en servidores sin escritorio el resumen del sistema, los procesos, los servicios, las conexiones, las aplicaciones de inicio y la auditoría de seguridad. ([0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a))
- **Página Contenedores**: Muestra el estado y el uso de los contenedores de Docker en modo de solo lectura. Esta página se activa en Configuración. ([66bf2ef](https://github.com/acc0mplish/GoodGood/commit/66bf2efc368f9bc844f51acc1bc24379a42127d9))
- **Inspeccionar proceso**: Muestra los subprocesos, identificadores, módulos y memoria de un proceso. ([6d8153c](https://github.com/acc0mplish/GoodGood/commit/6d8153ced4b578fb49eaa684454e417f2875890b))
- **Reglas por aplicación**: Las reglas permiten elegir la afinidad de procesador, la reserva de núcleos, el plan de energía y la prevención de la suspensión. Al cerrar la aplicación se restaura el plan de energía original. ([4805b5b](https://github.com/acc0mplish/GoodGood/commit/4805b5be46afbbf7e95ee88a68e1fbb10979fa2c), [b3fffe4](https://github.com/acc0mplish/GoodGood/commit/b3fffe41a5734dcf512f99e064d74f7b3e7a3889))
- **Vista previa y eventos de reglas**: Permite ver el resultado de una regla antes de aplicarla y el historial de lo aplicado. La aplicación se puede elegir entre los programas instalados, los archivos o las carpetas. ([681f50f](https://github.com/acc0mplish/GoodGood/commit/681f50f9fa61982a0b387c3306ba9aaa601a7373), [609987a](https://github.com/acc0mplish/GoodGood/commit/609987a6f3c27c6029aeea71c7324da97d15b0f6))
- **Condiciones de búsqueda**: Permite filtrar procesos, servicios, conexiones y otras listas por campo, unidad de tamaño e intervalo. Las condiciones se unen con and, or y paréntesis. ([5ef1604](https://github.com/acc0mplish/GoodGood/commit/5ef16046ff5fdcf1eeead6d3d8b92e645fb87c6f), [3821627](https://github.com/acc0mplish/GoodGood/commit/3821627de61c511d0269a414a5210ba07c511266))
- **Copiar**: El menú Más acciones copia la lista visible como tabla. Los menús de fila copian nombres, rutas, líneas de comandos y otros datos. ([a1c6d8f](https://github.com/acc0mplish/GoodGood/commit/a1c6d8f57b7e25fa453467af47c29e8e969fe77e), [c8d7b09](https://github.com/acc0mplish/GoodGood/commit/c8d7b0976be0996dfd9f992e77a0498aa36afd16))
- **Nuevo icono**: El icono y el logotipo de la aplicación son nuevos. El icono del área de notificación usa el nuevo logotipo de forma predeterminada y se conserva el estilo elegido anteriormente. ([5bb5cda](https://github.com/acc0mplish/GoodGood/commit/5bb5cda81896a9d3c6250b11c831e51c645dbe1d), [78323f8](https://github.com/acc0mplish/GoodGood/commit/78323f8340f7a2a9e13691bcca4685be07960d41))
- **Página Configuración**: Las ventanas anchas muestran las tarjetas de configuración en dos columnas. ([10da8ce](https://github.com/acc0mplish/GoodGood/commit/10da8ce5429b8bc1c3e2cd0e409a6e299746e749))

### Limitaciones conocidas

- **Corrección de vulnerabilidades**: Esta versión solo admite la auditoría y las evidencias. No incluye la función que cambia la configuración para corregir vulnerabilidades.
- **Windows Server**: La auditoría de seguridad y la página Registros solo se han probado en Windows 11. Aún no se han probado en Windows Server ni en un dominio.
- **Docker en WSL**: No se muestran los motores de Docker que se ejecutan dentro de WSL.

### Otros cambios

- **Origen y licencia**: GoodGood es una versión modificada de [Argus](https://github.com/Ray-lea/Argus). Se distribuye bajo AGPL-3.0-or-later, la misma licencia que el original.
