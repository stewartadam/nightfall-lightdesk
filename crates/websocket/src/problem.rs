// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! RFC 9457 errors for the versioned HTTP API.

use axum::{
    Json,
    body::Body,
    extract::Request,
    http::{Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::routes::API_BASE;

const MEDIA_TYPE: &str = "application/problem+json";

/// A feature owns both the serialized code and the status that accompanies it.
pub trait ProblemCode: serde::Serialize {
    /// Return the status sent in both the HTTP response and its problem document.
    fn status(&self) -> StatusCode;
}

/// A public error with a stable code. Only put client-safe text in the detail.
#[derive(Debug)]
pub struct ApiProblem<C> {
    code: C,
    detail: String,
}

impl<C: ProblemCode> ApiProblem<C> {
    /// Describe a handler failure without exposing internal error chains.
    pub fn new(code: C, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

impl<C: ProblemCode> IntoResponse for ApiProblem<C> {
    /// Use the HTTP reason as the title for the standard about:blank problem type.
    fn into_response(self) -> Response {
        let status = self.code.status();
        let body = Json(serde_json::json!({
            "type": "about:blank",
            "title": status.canonical_reason().unwrap_or("HTTP error"),
            "status": status.as_u16(),
            "code": self.code,
            "detail": self.detail,
        }));
        (
            status,
            [
                (header::CONTENT_TYPE, MEDIA_TYPE),
                (header::CACHE_CONTROL, "no-store"),
            ],
            body,
        )
            .into_response()
    }
}

/// Stable wire codes for framework failures without a feature-owned problem.
#[typeshare::typeshare]
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpProblemCode {
    UnsupportedApiVersion,
    RouteNotFound,
    MethodNotAllowed,
    Unauthorized,
    Forbidden,
    BadRequest,
    InvalidInput,
    UnsupportedMediaType,
    PayloadTooLarge,
    ServiceUnavailable,
    InternalError,
    RequestFailed,
}

/// Preserve arbitrary extractor and fallback statuses, including ones without a named code.
enum Rejection {
    UnsupportedVersion,
    Framework(StatusCode),
}

impl ProblemCode for Rejection {
    /// A missing major is a routing failure. Other rejections retain Axum's status.
    fn status(&self) -> StatusCode {
        match self {
            Self::UnsupportedVersion => StatusCode::NOT_FOUND,
            Self::Framework(status) => *status,
        }
    }
}

impl serde::Serialize for Rejection {
    /// A bare 401 says nothing about which authentication mechanism failed.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use HttpProblemCode as Code;
        let code = match self {
            Self::UnsupportedVersion => Code::UnsupportedApiVersion,
            Self::Framework(status) => match *status {
                StatusCode::NOT_FOUND => Code::RouteNotFound,
                StatusCode::METHOD_NOT_ALLOWED => Code::MethodNotAllowed,
                StatusCode::UNAUTHORIZED => Code::Unauthorized,
                StatusCode::FORBIDDEN => Code::Forbidden,
                StatusCode::BAD_REQUEST => Code::BadRequest,
                StatusCode::UNPROCESSABLE_ENTITY => Code::InvalidInput,
                StatusCode::UNSUPPORTED_MEDIA_TYPE => Code::UnsupportedMediaType,
                StatusCode::PAYLOAD_TOO_LARGE => Code::PayloadTooLarge,
                StatusCode::SERVICE_UNAVAILABLE => Code::ServiceUnavailable,
                _ if status.is_server_error() => Code::InternalError,
                _ => Code::RequestFailed,
            },
        };
        code.serialize(serializer)
    }
}

/// Recognize a version segment without capturing unversioned paths such as /validate.
pub(crate) fn version(path: &str) -> Option<&str> {
    let major = path.strip_prefix("/api/v")?.split('/').next()?;
    (!major.is_empty() && major.bytes().all(|b| b.is_ascii_digit())).then_some(major)
}

/// Normalize framework rejections without reading streamed bodies or reflecting extractor input.
pub(crate) async fn normalize_errors(request: Request, next: Next) -> Response {
    let Some(major) = version(request.uri().path()) else {
        return next.run(request).await;
    };
    let supported = API_BASE.strip_prefix("/api/v") == Some(major);
    let head = request.method() == Method::HEAD;
    let mut response = next.run(request).await;
    let status = response.status();
    if !(status.is_client_error() || status.is_server_error()) {
        return response;
    }
    if response
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|value| value == MEDIA_TYPE)
    {
        // Middleware can refuse HEAD before Axum has a chance to strip the body.
        if head {
            *response.body_mut() = Body::empty();
        }
        return response;
    }
    let code = if status == StatusCode::NOT_FOUND && !supported {
        Rejection::UnsupportedVersion
    } else {
        Rejection::Framework(status)
    };
    let mut problem = ApiProblem::new(code, status.canonical_reason().unwrap_or("Request failed"))
        .into_response();
    for name in [
        header::ALLOW,
        header::RETRY_AFTER,
        header::CONTENT_RANGE,
        header::WWW_AUTHENTICATE,
    ] {
        if let Some(value) = response.headers().get(&name) {
            problem.headers_mut().insert(name, value.clone());
        }
    }
    if head {
        *problem.body_mut() = Body::empty();
    }
    problem
}

#[cfg(test)]
mod tests {
    use axum::{body::to_bytes, extract::Path, middleware, routing::get};
    use tower_service::Service;

    use super::*;
    use crate::routes::{HttpRouteRegistry, api_path};

    /// Exercise Axum's own method, path and JSON rejections alongside feature errors.
    #[tokio::test]
    async fn versioned_responses_keep_their_wire_contract() {
        #[derive(serde::Serialize)]
        #[serde(rename_all = "snake_case")]
        enum ItemError {
            ItemMissing,
        }
        impl ProblemCode for ItemError {
            /// A missing item is distinct from a missing route.
            fn status(&self) -> StatusCode {
                StatusCode::NOT_FOUND
            }
        }
        let mut registry = HttpRouteRegistry::new();
        registry.register_api(
            "/progress",
            get(|| async {
                let stream = futures_util::stream::pending::<Result<String, std::io::Error>>();
                (
                    [(header::CONTENT_TYPE, "application/x-ndjson")],
                    Body::from_stream(stream),
                )
            }),
        );
        registry.register_api(
            "/items/{id}",
            get(|Path(id): Path<u32>| async move {
                if id == 0 {
                    return ApiProblem::new(ItemError::ItemMissing, "No such item").into_response();
                }
                [0_u8, 255].into_response()
            })
            .post(
                |Json(_): Json<serde_json::Map<String, serde_json::Value>>| async {
                    StatusCode::NO_CONTENT
                },
            ),
        );
        registry.register_api("/account", get(|| async { StatusCode::UNAUTHORIZED }));
        registry.register_api("/timeout", get(|| async { StatusCode::GATEWAY_TIMEOUT }));
        let mut router = registry
            .take_router()
            .layer(middleware::from_fn(normalize_errors));
        // A stream that never produces a chunk must still send its headers immediately.
        let request = Request::builder()
            .uri(api_path("/progress"))
            .body(Body::empty())
            .unwrap();
        let response =
            tokio::time::timeout(std::time::Duration::from_secs(1), router.call(request))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/x-ndjson"
        );
        for (method, path, input, expected, code) in [
            (
                Method::GET,
                api_path("/missing"),
                "",
                404,
                "route_not_found",
            ),
            (
                Method::GET,
                "/api/v12/items/1".into(),
                "",
                404,
                "unsupported_api_version",
            ),
            (Method::GET, api_path("/account"), "", 401, "unauthorized"),
            (Method::GET, api_path("/timeout"), "", 504, "internal_error"),
            (Method::GET, api_path("/items/0"), "", 404, "item_missing"),
            (Method::GET, api_path("/items/bad"), "", 400, "bad_request"),
            (
                Method::DELETE,
                api_path("/items/1"),
                "",
                405,
                "method_not_allowed",
            ),
            (Method::POST, api_path("/items/1"), "{", 400, "bad_request"),
            (
                Method::POST,
                api_path("/items/1"),
                "false",
                422,
                "invalid_input",
            ),
            (Method::POST, api_path("/items/1"), "{}", 204, ""),
            (Method::GET, api_path("/items/1"), "", 200, ""),
        ] {
            let request = Request::builder()
                .uri(path)
                .method(method)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(input))
                .unwrap();
            let response = router.call(request).await.unwrap();
            assert_eq!(response.status(), expected);
            if expected == 405 {
                assert!(response.headers().contains_key(header::ALLOW));
            }
            if !code.is_empty() {
                assert_eq!(response.headers()[header::CONTENT_TYPE], MEDIA_TYPE);
            }
            let body = to_bytes(response.into_body(), 1024).await.unwrap();
            match expected {
                200 => assert_eq!(body.as_ref(), &[0, 255]),
                204 => assert!(body.is_empty()),
                _ => {
                    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(value["status"], expected);
                    assert_eq!(value["code"], code);
                }
            }
        }
    }
}
