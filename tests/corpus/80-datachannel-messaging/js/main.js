/*
 *  Copyright (c) 2018 The WebRTC project authors. All Rights Reserved.
 *
 *  Use of this source code is governed by a BSD-style license
 *  that can be found in the LICENSE file in the root of the source
 *  tree.
 */
/* eslint no-unused-expressions: 0 */

// The sample's main.js without LitElement: the properties Lit watched are
// setters that write the page, and the root is the page's own section in
// place of a shadow root.

'use strict';

class MessagingSample {
  constructor(root) {
    this.root = root;
    this.root.querySelector('#connect').addEventListener('click', this.connect.bind(this));
    this.root.querySelector('#disconnect').addEventListener('click', this.disconnect.bind(this));
    this.root.querySelector('#sendLocal').addEventListener('click',
        e => this._sendMessage('#localOutgoing', this._localChannel));
    this.root.querySelector('#sendRemote').addEventListener('click',
        e => this._sendMessage('#remoteOutgoing', this._remoteChannel));
    this.connected = false;
    this.localMessages = '';
    this.remoteMessages = '';
  }

  get connected() {
    return this._connected;
  }

  set connected(value) {
    this._connected = value;
    this.root.querySelector('#connect').disabled = value;
    this.root.querySelector('#disconnect').disabled = !value;
    this.root.querySelector('#sendLocal').disabled = !value;
    this.root.querySelector('#sendRemote').disabled = !value;
  }

  get localMessages() {
    return this._localMessages;
  }

  set localMessages(value) {
    this._localMessages = value;
    this.root.querySelector('#localIncoming').value = value;
  }

  get remoteMessages() {
    return this._remoteMessages;
  }

  set remoteMessages(value) {
    this._remoteMessages = value;
    this.root.querySelector('#remoteIncoming').value = value;
  }

  disconnect() {
    this._pc1.close();
    this._pc2.close();
  }

  async connect() {
    console.log('connect!');
    try {
      const dataChannelParams = {ordered: true};
      this._pc1 = new RTCPeerConnection();
      this._pc1.addEventListener('icecandidate', async e => {
        console.log('local connection ICE candidate: ', e.candidate);
        await this._pc2.addIceCandidate(e.candidate);
      });
      this._pc2 = new RTCPeerConnection();
      this._pc2.addEventListener('icecandidate', async e => {
        console.log('remote connection ICE candidate: ', e.candidate);
        await this._pc1.addIceCandidate(e.candidate);
      });

      window.localChannel = this._localChannel = this._pc1
          .createDataChannel('messaging-channel', dataChannelParams);
      this._localChannel.binaryType = 'arraybuffer';
      this._localChannel.addEventListener('open', () => {
        console.log('Local channel open!');
        this.connected = true;
      });
      this._localChannel.addEventListener('close', () => {
        console.log('Local channel closed!');
        this.connected = false;
      });
      this._localChannel.addEventListener('message', this._onLocalMessageReceived.bind(this));

      this._pc2.addEventListener('datachannel', this._onRemoteDataChannel.bind(this));

      const initLocalOffer = async () => {
        const localOffer = await this._pc1.createOffer();
        console.log(`Got local offer ${JSON.stringify(localOffer)}`);
        const localDesc = this._pc1.setLocalDescription(localOffer);
        const remoteDesc = this._pc2.setRemoteDescription(localOffer);
        return Promise.all([localDesc, remoteDesc]);
      };

      const initRemoteAnswer = async () => {
        const remoteAnswer = await this._pc2.createAnswer();
        console.log(`Got remote answer ${JSON.stringify(remoteAnswer)}`);
        const localDesc = this._pc2.setLocalDescription(remoteAnswer);
        const remoteDesc = this._pc1.setRemoteDescription(remoteAnswer);
        return Promise.all([localDesc, remoteDesc]);
      };

      await initLocalOffer();
      await initRemoteAnswer();
    } catch (e) {
      console.log(e);
    }
  }

  _onLocalMessageReceived(event) {
    console.log(`Remote message received by local: ${event.data}`);
    this.localMessages += event.data + '\n';
  }

  _onRemoteDataChannel(event) {
    console.log(`onRemoteDataChannel: ${JSON.stringify(event)}`);
    window.remoteChannel = this._remoteChannel = event.channel;
    this._remoteChannel.binaryType = 'arraybuffer';
    this._remoteChannel.addEventListener('message', this._onRemoteMessageReceived.bind(this));
    this._remoteChannel.addEventListener('close', () => {
      console.log('Remote channel closed!');
      this.connected = false;
    });
  }

  _onRemoteMessageReceived(event) {
    console.log(`Local message received by remote: ${event.data}`);
    this.remoteMessages += event.data + '\n';
  }

  _sendMessage(selector, channel) {
    const textarea = this.root.querySelector(selector);
    const value = textarea.value;
    if (value === '') {
      console.log('Not sending empty message!');
      return;
    }
    console.log('Sending remote message: ', value);
    channel.send(value);
    textarea.value = '';
  }
}

window.messagingSample = new MessagingSample(document.querySelector('#messaging'));
