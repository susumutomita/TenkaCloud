# Capacity and startup recovery · 1280 px

A local TenkaCloud host ran with CTFd 3.8.9 from release source. Two teams shared a one-environment limit. The second participant kept the dialog open and started automatically after the first participant stopped their sample. Grey masks cover empty answer fields.

[Recording from waiting to startup (390 px)](./wait-en.mp4)

## One slot short if both teams start together

![One slot short if both teams start together](./trial-en-1280-capacity.png)

## Organizer downloads the event file

![Organizer downloads the event file](./trial-en-1280-file.png)

## The second participant waits for capacity

![The second participant waits for capacity](./trial-en-1280-waiting.png)

## The environment starts when capacity returns

![The environment starts when capacity returns](./trial-en-1280-ready.png)

## Organizer extends the deadline

![Organizer extends the deadline](./trial-en-1280-extend.png)

## Organizer adds a second sample

![Organizer adds a second sample](./trial-en-1280-added.png)

## Event record after teardown

![Event record after teardown](./trial-en-1280-cleanup.png)

In a separate trial, the temporary sample exited on launch during a 90-second maintenance window. The host detected the failed container and both users saw a notice in CTFd. The retry succeeded, the participant earned 100 points and the organizer confirmed teardown.

## Participant sees the failed start

![Participant sees the failed start](./trial-en-1280-failure.png)

## Organizer sees the affected challenge

![Organizer sees the affected challenge](./trial-en-1280-admin-failure.png)

## The participant retries successfully

![The participant retries successfully](./trial-en-1280-retry.png)

## The notice clears after recovery

![The notice clears after recovery](./trial-en-1280-admin-restored.png)
