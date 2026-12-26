SwaggerUIBundle({
  url: "/openapi.json",
  dom_id: "#swagger-ui",
  validatorUrl: null,
  persistAuthorization: false,
  queryConfigEnabled: false,
  tryItOutEnabled: false,
  supportedSubmitMethods: ["get", "post", "patch"],
  requestSnippetsEnabled: false,
  requestInterceptor: (request) => {
    const target = new URL(request.url, location.origin);
    if (
      target.origin !== location.origin ||
      (!target.pathname.startsWith("/api/") && target.pathname !== "/openapi.json")
    )
      throw new Error("Only this listener is allowed");
    return request;
  },
});
