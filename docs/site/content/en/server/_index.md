+++
title = "Server administration"
linkTitle = "Server"
description = "Configure an existing Xray or 3x-ui server and add an optional Telemost relay."
weight = 20
+++

Keep the public Xray inbound and the ordinary subscription in service. Add a loopback Xray inbound for the relay and enable discovery on a dedicated test subscription before rolling it out to other subscribers.

The server is [Xray-core](https://github.com/XTLS/Xray-core). You can configure it directly or use [3x-ui](https://docs.sanaei.dev/docs/), a web panel that manages Xray, client access, and subscriptions.
