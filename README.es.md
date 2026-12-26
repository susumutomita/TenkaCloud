<!-- markdownlint-disable MD033 -->
<div align="center">

[English](./README.md) | [日本語](./README.ja.md) | **Español**

# TenkaCloud

**Formación práctica en la nube para tu equipo.**<br>
Se aprende haciendo, y los resultados se ven en puntos.

<a href="https://tenkacloud.com/videos/lp/tenkacloud-60s.mp4">
  <img src="./docs/assets/lp-60s/tenkacloud-60s-preview.gif" alt="Presentación de TenkaCloud en 61 segundos: resolver y puntuar en el portal, organizar un evento desde una sola computadora y resolver el mismo problema en el Simulator local" width="800">
</a>
<br>
<sub>Presentación de 61 segundos (con música, sin narración; títulos en japonés). Todas las pantallas son capturas reales de una ejecución local.</sub>

</div>

> TenkaCloud es un proyecto independiente de código abierto. No está afiliado a Amazon Web Services, Inc. ni cuenta con su respaldo o patrocinio. AWS y las marcas relacionadas son marcas registradas de Amazon.com, Inc. o de sus filiales.

Este es un resumen. La versión de referencia es el [README en inglés](./README.md). Hay [un ejercicio para el navegador en español](https://tenkacloud.com/stop-the-leak/es/); el resto del producto y de la documentación está en inglés y japonés.

## Qué es

TenkaCloud es una plataforma de código abierto para organizar competencias prácticas de nube en tu propia infraestructura. Eliges los problemas, cada equipo recibe un entorno de trabajo y las respuestas se convierten en puntos. Sirve para batallas por equipos al estilo GameDay, para retos de banderas al estilo CTF o para una hora de práctica tranquila.

- **Empieza en una sola computadora.** No necesitas cuenta de AWS.
- **Usa AWS real cuando quieras.** Se aloja en la nube y cada equipo trabaja en su propia cuenta de AWS. El uso tiene costo.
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
