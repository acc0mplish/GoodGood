# Registro de cambios

[한국어](ko-KR.md) · [English](en-US.md) · **Español** · [Deutsch](de-DE.md) · [日本語](ja-JP.md) · [Français](fr-FR.md) · [Русский](ru-RU.md)

Cambios visibles para el usuario en cada versión de GoodGood. La numeración sigue el formato 2026.11.0: el año, el mes y el orden de la versión dentro de ese mes. Este archivo es una traducción del [registro de cambios en coreano](ko-KR.md), con correspondencia entrada por entrada.

## [2026.12.0](https://github.com/acc0mplish/GoodGood/compare/v2026.11.0...v2026.12.0) - 2026-12-27

### Cambios incompatibles

- **Servicio privilegiado**: El protocolo del servicio ha cambiado. Hasta que se actualice el servicio en Configuración, las reglas se ejecutan con los permisos del propio GoodGood. ([d06798c](https://github.com/acc0mplish/GoodGood/commit/d06798c7e9340aaaa52dae5ad6ba9bc650fbcfdb))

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

### Correcciones

- **Detalles del disco**: Si el sistema se bloquea mientras GoodGood lee un disco, la lectura automática se detiene desde el siguiente inicio. “Leer de nuevo” vuelve a leer el disco. ([1f3bb5a](https://github.com/acc0mplish/GoodGood/commit/1f3bb5a0360fc32c66899e04011e23786123c5d5))
- **Consejos**: El cuadro de consejos contraído ya no reaparece tras reiniciar. ([15d3c4a](https://github.com/acc0mplish/GoodGood/commit/15d3c4a841f55c7e2ed3e9bd23310793bc0ea8e1))

### Limitaciones conocidas

- **Corrección de vulnerabilidades**: Esta versión solo admite la auditoría y las evidencias. No incluye la función que cambia la configuración para corregir vulnerabilidades.
- **Windows Server**: La auditoría de seguridad y la página Registros solo se han probado en Windows 11. Aún no se han probado en Windows Server ni en un dominio.
- **Docker en WSL**: No se muestran los motores de Docker que se ejecutan dentro de WSL.

## 2026.11.0 - 2026-11-20

### Cambios incompatibles

- El identificador ha pasado a `dev.goodgood.taskmanager`, y ya no se leen los ajustes, el historial ni la caché de la versión anterior. ([95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275))
- La licencia ha pasado de AGPL-3.0-or-later a Apache-2.0, y el identificador del paquete de winget ha pasado a acc0mplish.GoodGood. ([d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2))

### Nuevas funciones

- El proyecto se ha renombrado a GoodGood, y el coreano es ahora el idioma de origen ([95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275))
- Relicenciado bajo Apache License 2.0, y la dirección del repositorio se ha movido a acc0mplish ([d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2))
- Las barras de desplazamiento se ocultan automáticamente al estilo superpuesto de Windows 11 ([baf1ffc](https://github.com/acc0mplish/GoodGood/commit/baf1ffca6c47f9cccc34638e127bf2b4ecbe5bd2))
- Las versiones siguen ahora el esquema YYYY.MM.N ([d8db761](https://github.com/acc0mplish/GoodGood/commit/d8db76133d4b638363257bb62c63decc0053bf88))

### Correcciones

- El sitio web se compila incluso con una lista de patrocinadores vacía ([f9c2c50](https://github.com/acc0mplish/GoodGood/commit/f9c2c5007fa716153c7f454901fff8a3f97a505d))
