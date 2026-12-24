#!/bin/sh
# Judges one answer. Exit 0: correct. Exit 1: wrong. Any other exit: the check itself failed,
# and the team loses nothing.
#
# The answer arrives on standard input. $TENKACLOUD_STACKS is a JSON file with the current
# stacks and their outputs, and $TENKACLOUD_STACK_NAMES lists one stack name per line.
# "aws" and the AWS SDKs reach the application's simulated AWS account without any settings.
read -r answer || [ -n "$answer" ] || exit 1
grep -Fqx -- "$answer" "$TENKACLOUD_STACK_NAMES"
