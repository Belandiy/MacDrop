#!/bin/bash
set -eu
cd "$(dirname "$0")/.."
npm ci
npm run build:mac
