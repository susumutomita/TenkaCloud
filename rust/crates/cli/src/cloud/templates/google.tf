# A TenkaCloud service on Google Cloud Run. Create it in the operator's own project, never in one of
# a competitor. No key of a service account is created anywhere.

terraform {
  required_version = ">= 1.9"
  required_providers {
    google = {
      source  = "hashicorp/google"
      version = "~> 7.0"
    }
  }
}

variable "project" {
  description = "The ID of the operator's project."
  type        = string
}

variable "region" {
  type    = string
  default = "asia-northeast1"
}

variable "name" {
  description = "How the names of the service's resources begin."
  type        = string
  default     = "tenkacloud"
  validation {
    condition     = can(regex("^[a-z][a-z0-9-]{0,18}[a-z0-9]$", var.name))
    error_message = "The name has 2 to 20 lowercase letters, digits and hyphens."
  }
}

variable "image" {
  description = "The image that \"tenkacloud cloud template image\" builds, in an Artifact Registry of the project."
  type        = string
}

variable "database_url" {
  description = "The address of the Turso database, which begins with libsql:// or https://."
  type        = string
}

variable "database_token_secret" {
  description = "The name of the secret in Secret Manager that holds the database's token."
  type        = string
}

variable "service_key_secret" {
  description = "The name of the secret in Secret Manager that holds the content of the file which \"tenkacloud cloud key\" writes."
  type        = string
}

variable "aws_account" {
  description = "The operator's AWS account, which the competitors' accounts let in. Empty without exercises in AWS."
  type        = string
  default     = ""
}

variable "aws_region" {
  type    = string
  default = "ap-northeast-1"
}

variable "other_clouds" {
  description = "Whether teams may also bring Google Cloud, Azure or Sakura Cloud. Google Cloud needs aws_account too."
  type        = bool
  default     = false
}

variable "require_identity" {
  description = "Lets nobody in with a key: every organization signs in with an identity provider of its own."
  type        = bool
  default     = false
}

variable "practice_battle" {
  description = "The problem ID of the Battle that people can play alone without an invitation."
  type        = string
  default     = ""
}

variable "practice_seats" {
  description = "How many of them can play at a time."
  type        = number
  default     = 0
}

variable "practice_minutes" {
  description = "How long each of them can play."
  type        = number
  default     = 30
}

provider "google" {
  project = var.project
  region  = var.region
}

data "google_project" "operator" {}

locals {
  # Cloud Run lets a service know its address before it exists.
  origins = {
    for role in ["admin", "participant"] :
    role => "https://${var.name}-${role}-${data.google_project.operator.number}.${var.region}.run.app"
  }
  # The role that "tenkacloud cloud aws-operator" creates for this service account.
  aws = var.aws_account == "" ? {} : {
    TENKACLOUD_AWS_ACCOUNT = var.aws_account
    TENKACLOUD_AWS_REGION  = var.aws_region
    TENKACLOUD_AWS_ROLE    = "arn:aws:iam::${var.aws_account}:role/TenkaCloud-Operator"
  }
  settings = merge(local.aws, {
    TENKACLOUD_ADMIN_ORIGIN       = local.origins.admin
    TENKACLOUD_PARTICIPANT_ORIGIN = local.origins.participant
    TENKACLOUD_OTHER_CLOUDS       = tostring(var.other_clouds)
    TENKACLOUD_REQUIRE_IDENTITY   = tostring(var.require_identity)
    TENKACLOUD_PRACTICE_BATTLE    = var.practice_seats == 0 ? "" : var.practice_battle
    TENKACLOUD_PRACTICE_SEATS     = var.practice_seats == 0 ? "" : tostring(var.practice_seats)
    TENKACLOUD_PRACTICE_MINUTES   = var.practice_seats == 0 ? "" : tostring(var.practice_minutes)
    TURSO_DATABASE_URL            = var.database_url
  })
  secrets = {
    TURSO_AUTH_TOKEN       = var.database_token_secret
    TENKACLOUD_SERVICE_KEY = var.service_key_secret
  }
}

# As whom the service runs. It may read its two secrets, and nothing else of the project.
resource "google_service_account" "service" {
  account_id   = var.name
  display_name = "TenkaCloud service"
}

resource "google_secret_manager_secret_iam_member" "read" {
  for_each  = local.secrets
  secret_id = each.value
  role      = "roles/secretmanager.secretAccessor"
  member    = google_service_account.service.member
}

resource "google_cloud_run_v2_service" "service" {
  for_each = local.origins
  name     = "${var.name}-${each.key}"
  location = var.region
  # Browsers reach it without an account of Google; the service itself checks every credential.
  invoker_iam_disabled = true

  template {
    service_account                  = google_service_account.service.email
    timeout                          = "60s"
    max_instance_request_concurrency = 200
    scaling {
      # One organizers' process always looks after what is due by the clock.
      min_instance_count = each.key == "admin" ? 1 : 0
      max_instance_count = 4
    }
    containers {
      image = var.image
      ports {
        container_port = 8080
      }
      resources {
        limits = {
          cpu    = "1"
          memory = "1Gi"
        }
        # Environments are created and removed after the answer that accepted it.
        cpu_idle          = false
        startup_cpu_boost = true
      }
      startup_probe {
        http_get {
          path = "/healthz"
        }
      }
      liveness_probe {
        http_get {
          path = "/healthz"
        }
      }
      dynamic "env" {
        for_each = merge(local.settings, { TENKACLOUD_ROLE = each.key })
        content {
          name  = env.key
          value = env.value
        }
      }
      dynamic "env" {
        for_each = local.secrets
        content {
          name = env.key
          value_source {
            secret_key_ref {
              secret  = env.value
              version = "latest"
            }
          }
        }
      }
    }
  }

  depends_on = [google_secret_manager_secret_iam_member.read]
}

output "admin" {
  description = "Where the organizers sign in."
  value       = local.origins.admin
}

output "participant" {
  description = "Where the participants sign in."
  value       = local.origins.participant
}

output "service_account_id" {
  description = "What to pass to the template of \"tenkacloud cloud aws-operator\" as GoogleServiceAccountId, which lets this service into AWS without a key."
  value       = google_service_account.service.unique_id
}
