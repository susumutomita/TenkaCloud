<!-- markdownlint-disable MD033 -->
<div align="center">

[English](./README.md) | [日本語](./README.ja.md) | **Español**

# TenkaCloud

**Practica el incidente antes de que te despierte.**<br>
Simulacros de nube y CTF de código abierto, en tu propia infraestructura. Apache 2.0.

<a href="https://tenkacloud.com/stop-the-leak/es/">
  <img src="./docs/assets/stop-the-leak/stop-the-leak.es.gif" alt="Un sitio ficticio para miembros: abrir tu propio registro funciona; al cambiar solo el número aparece la dirección de otro miembro" width="360">
</a>

**[▶ Detén esta fuga en tu navegador](https://tenkacloud.com/stop-the-leak/es/)**<br>
<sub>Sin registro, sin instalación y sin cuenta de AWS. El servidor es un programa dentro de la pestaña del navegador, y todos los nombres y direcciones son ficticios.</sub>

</div>

> TenkaCloud es un proyecto independiente de código abierto. No está afiliado a Amazon Web Services, Inc. ni cuenta con su respaldo o patrocinio. AWS y las marcas relacionadas son marcas registradas de Amazon.com, Inc. o de sus filiales.

Este es un resumen. La versión de referencia es el [README en inglés](./README.md). El ejercicio del navegador está en español; el resto del producto y de la documentación está en inglés y japonés.

## Qué es

Leer el informe de un incidente no es lo mismo que resolverlo. Con TenkaCloud, un equipo lo resuelve: eliges los problemas, cada equipo recibe un entorno de trabajo y las respuestas se convierten en puntos. Sirve para batallas por equipos al estilo GameDay, para retos de banderas al estilo CTF o para una hora de práctica tranquila.

- **Empieza en una sola computadora.** No necesitas cuenta de AWS.
- **Usa AWS real cuando quieras.** Se aloja en Lambda, en tu propia cuenta, y cada equipo trabaja en una cuenta separada. AWS cobra por el uso.
- **Lleva tus propios incidentes.** Convierte tu arquitectura en un [paquete privado de problemas](./README.md#add-your-own-problems).

## Pruébalo en tu computadora

Necesitas Git, Make, **Bun 1.4.4** y [Rust](https://rustup.rs) en macOS, Linux o WSL2. Los ejercicios con contenedores necesitan además Docker Engine con Compose v2.

```bash
git clone https://github.com/susumutomita/TenkaCloud.git
cd TenkaCloud
make install
make local
```

1. Abre la dirección del organizador que aparece en la terminal e inicia sesión con la clave que se muestra allí una sola vez.
2. Crea un evento, agrega equipos y elige problemas. Prepara sus entornos e inicia el evento.
3. Entrega a cada equipo su dirección y su clave.

Los pasos completos, los límites y los costos están en el [README en inglés](./README.md#quickstart).

## Participa

- ¿Encontraste un error o una frase que suena rara en español? [Abre un issue](https://github.com/susumutomita/TenkaCloud/issues). Puedes escribir en español.
- Los problemas están en [TenkaCloudChallenge](https://github.com/susumutomita/TenkaCloudChallenge).

## Licencia

[Apache License 2.0](./LICENSE)
